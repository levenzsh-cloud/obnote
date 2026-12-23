//! word-stats — ObNote example WASM plugin (see docs/plugin-sdk.md).
//!
//! No dependencies: the ABI is JSON over linear memory, so this file
//! shows the raw contract. Real plugins would use serde_json.

use std::collections::BTreeMap;

// --- ABI plumbing -----------------------------------------------------------

#[link(wasm_import_module = "env")]
extern "C" {
    fn host_call(ptr: i32, len: i32) -> i64;
}

#[no_mangle]
pub extern "C" fn obnote_alloc(len: i32) -> i32 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1) as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as i32
}

#[no_mangle]
pub extern "C" fn obnote_free(ptr: i32, len: i32) {
    if ptr > 0 && len > 0 {
        unsafe {
            drop(Vec::from_raw_parts(ptr as *mut u8, 0, len as usize));
        }
    }
}

fn unpack(packed: i64) -> String {
    let ptr = (packed >> 32) as i32;
    let len = (packed & 0xffff_ffff) as i32;
    if ptr <= 0 || len <= 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) }.to_vec();
    obnote_free(ptr, len);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn pack(text: String) -> i64 {
    let bytes = text.into_bytes();
    let len = bytes.len() as i32;
    let ptr = obnote_alloc(len);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    }
    ((ptr as i64) << 32) | (len as i64)
}

fn read_input(ptr: i32, len: i32) -> String {
    if ptr <= 0 || len <= 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Call a host method; returns the raw JSON envelope.
fn host(method: &str, params_json: &str) -> String {
    let request = format!(r#"{{"method":"{method}","params":{params_json}}}"#);
    let packed = unsafe { host_call(request.as_ptr() as i32, request.len() as i32) };
    unpack(packed)
}

fn host_ok(response: &str) -> bool {
    response.contains("\"ok\":true")
}

fn escape(text: &str) -> String {
    let mut out = String::new();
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
    out
}

/// Extract a JSON string field value (minimal unescape) — enough for the
/// SDK example; production plugins should use a JSON crate.
fn json_string_field<'a>(json: &'a str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\":\"");
    let start = json.find(&needle)? + needle.len();
    let mut out = String::new();
    let mut chars = json[start..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    Some(out)
}

// --- stats ------------------------------------------------------------------

struct Stats {
    notes: usize,
    words: usize,
    tags: BTreeMap<String, usize>,
    top: Vec<(String, usize)>,
}

fn collect_stats() -> Stats {
    let response = host("vault.listNotes", "{}");
    let notes = response.matches("\"path\":").count();
    let mut words = 0usize;
    let mut rest = response.as_str();
    while let Some(at) = rest.find("\"wordCount\":") {
        let tail = &rest[at + "\"wordCount\":".len()..];
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        words += digits.parse::<usize>().unwrap_or(0);
        rest = tail;
    }
    // Tag frequencies from each note's "tags":[...] array.
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    let mut rest = response.as_str();
    while let Some(at) = rest.find("\"tags\":[") {
        let tail = &rest[at + "\"tags\":[".len()..];
        let end = tail.find(']').unwrap_or(tail.len());
        for raw in tail[..end].split(',') {
            let tag = raw.trim().trim_matches('"');
            if !tag.is_empty() {
                *tags.entry(tag.to_string()).or_default() += 1;
            }
        }
        rest = &tail[end.min(tail.len())..];
    }
    // Top notes by wordCount with their titles (title precedes wordCount).
    let mut top: Vec<(String, usize)> = Vec::new();
    for chunk in response.split("\"title\":\"").skip(1) {
        let title: String = chunk.chars().take_while(|c| *c != '"').collect();
        if let Some(at) = chunk.find("\"wordCount\":") {
            let tail = &chunk[at + "\"wordCount\":".len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            top.push((title, digits.parse().unwrap_or(0)));
        }
    }
    top.sort_by(|a, b| b.1.cmp(&a.1));
    top.truncate(5);
    Stats { notes, words, tags, top }
}

fn show_tags() -> bool {
    let response = host("storage.get", r#"{"key":"showTags"}"#);
    !response.contains("\"value\":false")
}

fn stats_schema() -> String {
    let stats = collect_stats();
    let avg = if stats.notes > 0 { stats.words / stats.notes } else { 0 };
    let mut tag_rows = String::new();
    let mut tag_list: Vec<(&String, &usize)> = stats.tags.iter().collect();
    tag_list.sort_by(|a, b| b.1.cmp(a.1));
    for (tag, count) in tag_list.iter().take(8) {
        if !tag_rows.is_empty() {
            tag_rows.push(',');
        }
        tag_rows.push_str(&format!(r##"["#{}","{}"]"##, escape(tag), count));
    }
    let mut top_items = String::new();
    for (title, count) in &stats.top {
        if !top_items.is_empty() {
            top_items.push(',');
        }
        top_items.push_str(&format!(
            r#"{{"label":"{}","hint":"{} 字"}}"#,
            escape(title),
            count
        ));
    }
    let tags_card = if show_tags() {
        format!(
            r#",{{"type":"card","title":"标签分布","children":[{{"type":"table","columns":["标签","笔记数"],"rows":[{tag_rows}]}}]}}"#
        )
    } else {
        String::new()
    };
    format!(
        r#"{{"type":"column","children":[
          {{"type":"heading","level":2,"text":"字数统计"}},
          {{"type":"text","muted":true,"text":"由 WASM 示例插件 word-stats 通过 vault:read 权限实时统计。"}},
          {{"type":"card","title":"Vault 概览","children":[
            {{"type":"table","columns":["指标","数值"],"rows":[
              ["笔记数","{notes}"],["总字数","{words}"],["平均每篇","{avg} 字"],["标签种类","{tag_kinds}"]
            ]}}
          ]}},
          {{"type":"card","title":"字数最多的笔记","children":[
            {{"type":"list","items":[{top_items}]}}
          ]}}{tags_card},
          {{"type":"row","children":[
            {{"type":"button","label":"刷新","event":"refresh"}},
            {{"type":"button","label":"插入统计到当前笔记","variant":"primary","event":"insert"}}
          ]}}
        ]}}"#,
        notes = stats.notes,
        words = stats.words,
        avg = avg,
        tag_kinds = stats.tags.len(),
    )
}

fn settings_schema() -> String {
    format!(
        r#"{{"type":"column","children":[
          {{"type":"heading","level":3,"text":"字数统计设置"}},
          {{"type":"toggle","label":"在视图中显示标签分布","checked":{},"event":"toggle-tags"}},
          {{"type":"text","muted":true,"text":"设置经 storage.get/set 存入插件私有 data.json。"}}
        ]}}"#,
        show_tags()
    )
}

fn insert_stats() -> bool {
    let stats = collect_stats();
    let text = format!(
        "\n> [!info] 字数统计\n> Vault 共 {} 篇笔记、{} 字、{} 种标签（word-stats 插件插入）。\n",
        stats.notes,
        stats.words,
        stats.tags.len()
    );
    let response = host(
        "editor.insertText",
        &format!(r#"{{"text":"{}"}}"#, escape(&text)),
    );
    if host_ok(&response) {
        host("ui.notice", r#"{"message":"字数统计已插入当前笔记"}"#);
        true
    } else {
        host(
            "ui.notice",
            r#"{"message":"插入失败：需要 editor:write 权限且打开一篇笔记"}"#,
        );
        false
    }
}

// --- exports ----------------------------------------------------------------

#[no_mangle]
pub extern "C" fn obnote_on_load() -> i32 {
    host("log", r#"{"message":"word-stats loaded"}"#);
    0
}

#[no_mangle]
pub extern "C" fn obnote_on_unload() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn obnote_on_command(ptr: i32, len: i32) -> i64 {
    let payload = read_input(ptr, len);
    let command = json_string_field(&payload, "commandId").unwrap_or_default();
    let response = match command.as_str() {
        "insert-stats" => format!(r#"{{"ok":{}}}"#, insert_stats()),
        "open-stats" => r#"{"ok":true,"openView":"stats"}"#.to_string(),
        _ => r#"{"ok":false,"error":"unknown command"}"#.to_string(),
    };
    pack(response)
}

#[no_mangle]
pub extern "C" fn obnote_on_view_render(ptr: i32, len: i32) -> i64 {
    let payload = read_input(ptr, len);
    let view = json_string_field(&payload, "viewId").unwrap_or_default();
    let schema = if view == "__settings" {
        settings_schema()
    } else {
        stats_schema()
    };
    pack(schema)
}

#[no_mangle]
pub extern "C" fn obnote_on_event(ptr: i32, len: i32) -> i64 {
    let payload = read_input(ptr, len);
    let view = json_string_field(&payload, "viewId").unwrap_or_default();
    let event = json_string_field(&payload, "eventId").unwrap_or_default();
    let schema = match event.as_str() {
        "insert" => {
            insert_stats();
            stats_schema()
        }
        "toggle-tags" => {
            let value = payload.contains("\"value\":true");
            host(
                "storage.set",
                &format!(r#"{{"key":"showTags","value":{value}}}"#),
            );
            if view == "__settings" {
                settings_schema()
            } else {
                stats_schema()
            }
        }
        _ => stats_schema(),
    };
    pack(schema)
}

#[no_mangle]
pub extern "C" fn obnote_on_code_block(ptr: i32, len: i32) -> i64 {
    let payload = read_input(ptr, len);
    let source = json_string_field(&payload, "source").unwrap_or_default();
    let chars = source.chars().count();
    let words = source.split_whitespace().count();
    let lines = source.lines().count();
    pack(format!(
        r#"{{"type":"card","title":"wordstats 代码块","children":[
          {{"type":"table","columns":["指标","数值"],"rows":[
            ["行数","{lines}"],["词数","{words}"],["字符数","{chars}"]
          ]}},
          {{"type":"text","muted":true,"text":"由 word-stats 插件的 codeBlockProcessors 渲染。"}}
        ]}}"#
    ))
}
