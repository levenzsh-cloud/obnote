//! Typed Properties（frontmatter 属性）纯逻辑模块。
//!
//! 设计原则（保守解析，借鉴 Obsidian Properties 的行为原则，不抄任何代码）：
//!
//! - frontmatter 中可解析的键值按类型呈现（文本/数字/复选框/日期/日期时间/
//!   标签/别名/列表/链接），可就地编辑；
//! - 未知/复杂 YAML（嵌套 map、块标量、锚点/别名/标签、流式 map、重复 key 的
//!   后续项等）原样保留、只读，`set_property` / `remove_property` 必须拒绝，
//!   绝不重写；
//! - 就地编辑只替换目标 key 的行（块列表替换其全部行），保留行尾注释、
//!   其他行逐字节不变，保留文件原有换行风格（LF / CRLF）；
//! - 整体语法坏的 YAML（tab 缩进、未闭合引号、未闭合 `[`、行内列表语法错误
//!   等）给出中文错误说明且全部只读，绝不崩溃、绝不自动修复。
//!
//! 约定细节：
//!
//! - [`Property::raw`] 为行内值文本（trim 后、不含行尾注释）；块列表的 `raw`
//!   是用各 item 原始文本合成的行内列表文本，如 `[a, "b, c"]`；复杂/只读项的
//!   `raw` 保留原文（多行结构以 `\n` 连接原始行，含缩进）。
//! - 块列表被 `set_property` 替换为单行时：key 行的行尾注释保留在新行尾；
//!   item 行的行尾注释与块内独立注释行会以独立注释行形式保留在新行之后
//!   （原顺序），块内空行丢弃。`remove_property` 删除块列表时保留块内独立
//!   注释行，item 行及其行尾注释随属性一并删除。
//! - 删除属性后保留空的 frontmatter fence，不自动删除整个 frontmatter。
//! - 存在重复 key 时可 `set_property` 修改第一项（后续项原样不动），但
//!   `remove_property` 拒绝（删掉第一项会让重复项“复活”，需手动清理）。
//! - [`property_map`] 只含可解析（即可编辑）项；坏 YAML 时为空表。

use std::collections::BTreeMap;

/// 属性类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropType {
    Text,
    Number,
    Checkbox,
    Date,
    Datetime,
    Tags,
    Aliases,
    List,
    Link,
}

impl PropType {
    pub fn as_str(&self) -> &'static str {
        match self {
            PropType::Text => "text",
            PropType::Number => "number",
            PropType::Checkbox => "checkbox",
            PropType::Date => "date",
            PropType::Datetime => "datetime",
            PropType::Tags => "tags",
            PropType::Aliases => "aliases",
            PropType::List => "list",
            PropType::Link => "link",
        }
    }

    pub fn from_str(s: &str) -> Option<PropType> {
        match s.trim().to_ascii_lowercase().as_str() {
            "text" => Some(PropType::Text),
            "number" => Some(PropType::Number),
            "checkbox" => Some(PropType::Checkbox),
            "date" => Some(PropType::Date),
            "datetime" => Some(PropType::Datetime),
            "tags" => Some(PropType::Tags),
            "aliases" => Some(PropType::Aliases),
            "list" => Some(PropType::List),
            "link" => Some(PropType::Link),
            _ => None,
        }
    }

    pub fn icon_name(&self) -> &'static str {
        match self {
            PropType::Text => "type",
            PropType::Number => "sigma",
            PropType::Checkbox => "square-check",
            PropType::Date => "calendar-days",
            PropType::Datetime => "calendar-clock",
            PropType::Tags => "tags",
            PropType::Aliases => "link",
            PropType::List => "list",
            PropType::Link => "link",
        }
    }

    pub fn label_cn(&self) -> &'static str {
        match self {
            PropType::Text => "文本",
            PropType::Number => "数字",
            PropType::Checkbox => "复选框",
            PropType::Date => "日期",
            PropType::Datetime => "日期时间",
            PropType::Tags => "标签",
            PropType::Aliases => "别名",
            PropType::List => "列表",
            PropType::Link => "链接",
        }
    }

    pub fn all() -> &'static [PropType] {
        &[
            PropType::Text,
            PropType::Number,
            PropType::Checkbox,
            PropType::Date,
            PropType::Datetime,
            PropType::Tags,
            PropType::Aliases,
            PropType::List,
            PropType::Link,
        ]
    }
}

/// 属性值。`Date` / `DateTime` 保存校验通过的原始文本；`Link` 保存
/// `[[...]]` 内部的目标文本（不含方括号）。
#[derive(Debug, Clone, PartialEq)]
pub enum PropValue {
    Null,
    Text(String),
    Number(f64),
    Bool(bool),
    Date(String),
    DateTime(String),
    List(Vec<String>),
    Link(String),
}

impl PropValue {
    /// 展示文本：列表逗号连接，bool 显示 `true`/`false`，Null 为空串，
    /// Link 显示目标文本（不含 `[[]]`）。
    pub fn display(&self) -> String {
        match self {
            PropValue::Null => String::new(),
            PropValue::Text(s) => s.clone(),
            PropValue::Number(n) => format_number_display(*n),
            PropValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            PropValue::Date(s) | PropValue::DateTime(s) => s.clone(),
            PropValue::List(items) => items.join(", "),
            PropValue::Link(s) => s.clone(),
        }
    }

    /// 转列表：List 原样，Text 单元素，Null 空，其余单元素
    /// （Link 为 `[[目标]]` 形式，与列表 item 的表示一致）。
    #[allow(dead_code)] // pub API surface
    pub fn as_list(&self) -> Vec<String> {
        match self {
            PropValue::Null => Vec::new(),
            PropValue::List(items) => items.clone(),
            PropValue::Link(s) => vec![format!("[[{}]]", s)],
            other => vec![other.display()],
        }
    }
}

/// 一条属性。
#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    pub key: String,
    pub ty: PropType,
    pub value: PropValue,
    /// 原始 YAML 值文本（行内值部分 trim 后、不含行尾注释；块列表为合成的
    /// 行内列表文本；复杂结构为原文，见模块文档）。
    pub raw: String,
    /// false = 复杂/未知 YAML，只读，set/remove 必须拒绝。
    pub editable: bool,
}

/// frontmatter 解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFrontmatter {
    pub has_frontmatter: bool,
    pub properties: Vec<Property>,
    /// 坏 YAML 时的中文错误说明；Some 时全部只读。
    pub error: Option<String>,
}

/// 解析文档开头的 frontmatter 属性。无 frontmatter（含无 closing fence）
/// 时 `has_frontmatter = false`、属性为空、无错误。
pub fn parse_properties(content: &str) -> ParsedFrontmatter {
    let doc = parse_document(content);
    ParsedFrontmatter {
        has_frontmatter: doc.has_frontmatter,
        properties: doc.entries.iter().map(|e| e.prop.clone()).collect(),
        error: doc.error,
    }
}

/// 类型推断：key 为 tags/tag → Tags，aliases/alias → Aliases；
/// true/false → Checkbox；数字 → Number；`YYYY-MM-DD` 合法日期 → Date；
/// 含 `T` 的日期时间 → Datetime；`[[..]]` → Link；`[..]` 或块列表 → List；
/// 其余 Text。引号包裹的标量除链接外都是 Text（`"123"` 不是数字）。
pub fn infer_type(key: &str, raw: &str) -> PropType {
    if is_tags_key(key) {
        return PropType::Tags;
    }
    if is_aliases_key(key) {
        return PropType::Aliases;
    }
    let (value, _, _) = strip_comment(raw.trim());
    let v = value.trim();
    if v.is_empty() {
        return PropType::Text;
    }
    // 块列表文本（多行 `- item`）。
    if v == "-" || v.starts_with("- ") || v.starts_with("-\t") {
        return PropType::List;
    }
    if v.starts_with('"') || v.starts_with('\'') {
        if let Ok(decoded) = parse_quoted_scalar(v) {
            if link_inner(&decoded).is_some() {
                return PropType::Link;
            }
        }
        return PropType::Text;
    }
    if link_inner(v).is_some() {
        return PropType::Link;
    }
    if v.starts_with('[') {
        return PropType::List;
    }
    if parse_bool(v).is_some() {
        return PropType::Checkbox;
    }
    if is_valid_date(v) {
        return PropType::Date;
    }
    if is_valid_datetime(v) {
        return PropType::Datetime;
    }
    if is_number_str(v) {
        return PropType::Number;
    }
    PropType::Text
}

/// 把用户输入（按类型）格式化为 YAML 值文本（单行，可直接传给
/// [`set_property`]）：
/// - Text：必要时加双引号转义（空输入 → 空串，即 YAML 空值）；
/// - List/Tags/Aliases：输入逗号分隔 → `[a, b]`（空输入 → `[]`；
///   Tags 的 `#` 前缀会被去掉并校验标签合法性）；
/// - Checkbox → `true`/`false`；Number/Date/Datetime 严格校验
///   （空输入报错，清空请用 remove 或直接 set 空值）；
/// - Link → `"[[x]]"`（已带 `[[]]` 或引号则规范化）。
pub fn format_value(ty: PropType, input: &str) -> Result<String, String> {
    match ty {
        PropType::Text => {
            if input.is_empty() {
                Ok(String::new())
            } else {
                Ok(format_scalar(input, false))
            }
        }
        PropType::Number => {
            let v = input.trim();
            if v.is_empty() || !is_number_str(v) {
                return Err(format!("数字格式不正确：「{}」", input.trim()));
            }
            Ok(normalize_number(v))
        }
        PropType::Checkbox => match input.trim().to_ascii_lowercase().as_str() {
            "true" => Ok("true".to_string()),
            "false" => Ok("false".to_string()),
            _ => Err(format!("复选框只能是 true 或 false：「{}」", input.trim())),
        },
        PropType::Date => {
            let v = input.trim();
            if is_valid_date(v) {
                Ok(v.to_string())
            } else {
                Err(format!("日期格式不正确，应为合法的 YYYY-MM-DD：「{}」", v))
            }
        }
        PropType::Datetime => {
            let v = input.trim();
            if is_valid_datetime(v) {
                Ok(normalize_datetime(v))
            } else {
                Err(format!(
                    "日期时间格式不正确，应为 YYYY-MM-DDTHH:MM[:SS]：「{}」",
                    v
                ))
            }
        }
        PropType::List | PropType::Tags | PropType::Aliases => {
            let mut items: Vec<String> = Vec::new();
            for part in input.split(',') {
                let item = part.trim();
                if item.is_empty() {
                    continue;
                }
                if ty == PropType::Tags {
                    let tag = item.strip_prefix('#').unwrap_or(item);
                    if tag.is_empty()
                        || tag
                            .chars()
                            .any(|c| c.is_whitespace() || "#,[]{}".contains(c))
                    {
                        return Err(format!("标签格式不正确：「{}」", item));
                    }
                    items.push(format_scalar(tag, true));
                } else {
                    items.push(format_scalar(item, true));
                }
            }
            Ok(format!("[{}]", items.join(", ")))
        }
        PropType::Link => {
            let mut v = input.trim().to_string();
            if (v.starts_with('"') || v.starts_with('\'')) && parse_quoted_scalar(&v).is_ok() {
                v = parse_quoted_scalar(&v).unwrap();
            }
            let inner = match link_inner(v.trim()) {
                Some(inner) => inner,
                None => v.trim().to_string(),
            };
            if inner.is_empty() || inner.contains(['[', ']', '\n', '\r']) {
                return Err(format!("链接目标不正确：「{}」", input.trim()));
            }
            Ok(quote_double(&format!("[[{}]]", inner)))
        }
    }
}

/// Relation 写回：目标路径列表 -> YAML 链接列表
/// `["[[任务/A]]", "[[任务/B]]"]`（用路径而非标题，避免重名歧义；
/// 标题含逗号/括号也不受文本 buffer 切分影响）。空列表 -> `[]`。
pub fn format_link_list(targets: &[String]) -> String {
    let items: Vec<String> = targets
        .iter()
        .map(|t| {
            let inner = t.strip_suffix(".md").unwrap_or(t);
            quote_double(&format!("[[{inner}]]"))
        })
        .collect();
    format!("[{}]", items.join(", "))
}

/// 就地设置属性：只替换该 key 的行（块列表替换其全部行），保留行尾注释、
/// 其他行逐字节不变；key 不存在则插入到 closing fence 前；无 frontmatter
/// 则在文件头创建。目标只读/坏 YAML/非法 key 或值返回 Err 中文说明。
/// `yaml_value` 是 YAML 值文本（通常来自 [`format_value`]），空串表示空值。
pub fn set_property(content: &str, key: &str, yaml_value: &str) -> Result<String, String> {
    validate_key(key)?;
    let value = validate_yaml_value(yaml_value)?;
    let doc = parse_document(content);
    let newline = dominant_newline(content);

    if !doc.has_frontmatter {
        let line = key_value_line(key, &value);
        return Ok(format!(
            "---{nl}{line}{nl}---{nl}{content}",
            nl = newline,
            line = line,
            content = content
        ));
    }
    if let Some(err) = &doc.error {
        return Err(format!("frontmatter YAML 有误，已只读，拒绝编辑：{}", err));
    }

    match doc.entries.iter().find(|e| e.prop.key == key) {
        Some(entry) => {
            if !entry.prop.editable {
                return Err(format!(
                    "属性「{}」是复杂或只读 YAML，不能就地编辑，请在源码中手动修改",
                    key
                ));
            }
            let first = &doc.lines[entry.start_line];
            let prefix = &first.content(content)[..=entry.colon_idx];
            let mut new_line = prefix.to_string();
            if !value.is_empty() {
                new_line.push(' ');
                new_line.push_str(&value);
            }
            if let Some(comment) = &entry.key_comment {
                new_line.push(' ');
                new_line.push_str(comment);
            }
            let ending = first.ending(content);
            let ending = if ending.is_empty() { newline } else { ending };
            let mut replacement = String::new();
            replacement.push_str(&new_line);
            replacement.push_str(ending);
            // 块列表内的注释以独立注释行保留（见模块文档）。
            for extra in &entry.extra_comments {
                replacement.push_str(&extra.text);
                replacement.push_str(ending);
            }
            Ok(replace_lines(
                content,
                &doc,
                entry.start_line,
                entry.end_line,
                &replacement,
            ))
        }
        None => {
            let closing = doc
                .closing_line
                .expect("has_frontmatter 必有 closing fence");
            let insert_at = doc.lines[closing].start;
            let mut out = String::with_capacity(content.len() + key.len() + value.len() + 4);
            out.push_str(&content[..insert_at]);
            out.push_str(&key_value_line(key, &value));
            out.push_str(newline);
            out.push_str(&content[insert_at..]);
            Ok(out)
        }
    }
}

/// 删除属性（整行/块列表全部行）。无 frontmatter、属性不存在、目标只读、
/// 坏 YAML、存在重复 key 时返回 Err 中文说明。删除后保留 frontmatter fence。
pub fn remove_property(content: &str, key: &str) -> Result<String, String> {
    validate_key(key)?;
    let doc = parse_document(content);
    if !doc.has_frontmatter {
        return Err(format!("没有 frontmatter，属性「{}」不存在", key));
    }
    if let Some(err) = &doc.error {
        return Err(format!("frontmatter YAML 有误，已只读，拒绝编辑：{}", err));
    }
    let entry = match doc.entries.iter().find(|e| e.prop.key == key) {
        Some(e) => e,
        None => return Err(format!("属性「{}」不存在", key)),
    };
    if !entry.prop.editable {
        return Err(format!(
            "属性「{}」是复杂或只读 YAML，不能就地删除，请在源码中手动修改",
            key
        ));
    }
    if doc.entries.iter().filter(|e| e.prop.key == key).count() > 1 {
        return Err(format!(
            "属性「{}」存在重复键，删除会让重复项生效，请在源码中手动清理",
            key
        ));
    }
    // 块内独立注释行保留；item 行及其行尾注释随属性删除。
    let first = &doc.lines[entry.start_line];
    let ending = first.ending(content);
    let ending = if ending.is_empty() {
        dominant_newline(content)
    } else {
        ending
    };
    let mut replacement = String::new();
    for extra in entry.extra_comments.iter().filter(|c| c.standalone) {
        replacement.push_str(&extra.text);
        replacement.push_str(ending);
    }
    Ok(replace_lines(
        content,
        &doc,
        entry.start_line,
        entry.end_line,
        &replacement,
    ))
}

/// 供索引/查询用：key -> PropValue（只含可解析项；坏 YAML 时为空表，
/// 重复 key 只取第一项，复杂/只读项不含）。
pub fn property_map(content: &str) -> BTreeMap<String, PropValue> {
    let doc = parse_document(content);
    let mut map = BTreeMap::new();
    for entry in &doc.entries {
        if entry.prop.editable {
            map.entry(entry.prop.key.clone())
                .or_insert_with(|| entry.prop.value.clone());
        }
    }
    map
}

// ---------------------------------------------------------------------------
// 内部解析：行级扫描 + 保守分类。独立实现，不依赖 crate 内其他模块。
// ---------------------------------------------------------------------------

/// 一行的字节范围（content 不含换行符，end 含换行符）。
#[derive(Debug, Clone, Copy)]
struct LineInfo {
    start: usize,
    content_end: usize,
    end: usize,
}

impl LineInfo {
    fn content<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.content_end]
    }
    fn ending<'a>(&self, src: &'a str) -> &'a str {
        &src[self.content_end..self.end]
    }
}

/// 块列表内需要保留的注释。
#[derive(Debug, Clone)]
struct ExtraComment {
    /// true = 独立注释行；false = item 行的行尾注释。
    standalone: bool,
    /// 注释文本（含 `#`）。
    text: String,
}

#[derive(Debug, Clone)]
struct Entry {
    prop: Property,
    /// key 行下标。
    start_line: usize,
    /// 结束行下标（不含）；块列表/复杂结构含其全部行。
    end_line: usize,
    /// key 行内冒号的字节下标（替换时保留冒号及之前的原文）。
    colon_idx: usize,
    /// key 行的行尾注释（含 `#`）。
    key_comment: Option<String>,
    extra_comments: Vec<ExtraComment>,
}

#[derive(Debug)]
struct Doc {
    has_frontmatter: bool,
    closing_line: Option<usize>,
    lines: Vec<LineInfo>,
    entries: Vec<Entry>,
    error: Option<String>,
}

fn split_lines(src: &str) -> Vec<LineInfo> {
    let bytes = src.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let content_end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push(LineInfo {
                start,
                content_end,
                end: i + 1,
            });
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(LineInfo {
            start,
            content_end: bytes.len(),
            end: bytes.len(),
        });
    }
    lines
}

/// 文件主导换行：CRLF 占多数（或与 LF 持平且存在）时用 CRLF，否则 LF。
fn dominant_newline(content: &str) -> &'static str {
    let crlf = content.matches("\r\n").count();
    let lf = content.matches('\n').count() - crlf;
    if crlf > 0 && crlf >= lf {
        "\r\n"
    } else {
        "\n"
    }
}

fn key_value_line(key: &str, value: &str) -> String {
    if value.is_empty() {
        format!("{}:", key)
    } else {
        format!("{}: {}", key, value)
    }
}

fn replace_lines(
    content: &str,
    doc: &Doc,
    start_line: usize,
    end_line: usize,
    replacement: &str,
) -> String {
    let start = doc.lines[start_line].start;
    let end = doc.lines[end_line - 1].end;
    let mut out = String::with_capacity(content.len() + replacement.len());
    out.push_str(&content[..start]);
    out.push_str(replacement);
    out.push_str(&content[end..]);
    out
}

fn is_blank_or_comment(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn is_indented(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t')
}

fn indent_width(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

fn has_tab_indent(line: &str) -> bool {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .any(|b| b == b'\t')
}

/// 是否为块列表 item 行（`-` 或 `- ...`，按 trim 后判断）。
fn is_dash_item(trimmed: &str) -> bool {
    trimmed == "-" || trimmed.starts_with("- ") || trimmed.starts_with("-\t")
}

fn parse_document(content: &str) -> Doc {
    let lines = split_lines(content);
    let empty = |lines: Vec<LineInfo>| Doc {
        has_frontmatter: false,
        closing_line: None,
        lines,
        entries: Vec::new(),
        error: None,
    };
    // frontmatter 识别：文件以 ---\n 或 ---\r\n 开头，closing fence 为
    // 单独一行 ---（允许尾随空格）。无 closing fence = 无 frontmatter。
    if !(content.starts_with("---\n") || content.starts_with("---\r\n")) {
        return empty(lines);
    }
    let closing = (1..lines.len())
        .find(|&i| lines[i].content(content).trim_end_matches([' ', '\t']) == "---");
    let closing = match closing {
        Some(c) => c,
        None => return empty(lines),
    };

    let mut entries: Vec<Entry> = Vec::new();
    let mut error: Option<String> = None;
    let mut seen_keys: Vec<String> = Vec::new();
    let set_error = |error: &mut Option<String>, msg: String| {
        if error.is_none() {
            *error = Some(msg);
        }
    };

    let mut i = 1usize;
    while i < closing {
        let line = lines[i].content(content);
        if is_blank_or_comment(line) {
            i += 1;
            continue;
        }
        if has_tab_indent(line) {
            set_error(
                &mut error,
                format!("第 {} 行 YAML 语法错误：不能用 tab 缩进", i + 1),
            );
            i += 1;
            continue;
        }
        if is_indented(line) {
            set_error(
                &mut error,
                format!("第 {} 行 YAML 语法错误：意外的缩进行", i + 1),
            );
            i += 1;
            continue;
        }
        let (key, colon_idx, complex_key) = match find_key_separator(line) {
            Some(found) => found,
            None => {
                set_error(
                    &mut error,
                    format!(
                        "第 {} 行 YAML 语法错误：frontmatter 应为 key: value 映射",
                        i + 1
                    ),
                );
                i += 1;
                continue;
            }
        };
        let value_part = line[colon_idx + 1..].trim_start_matches([' ', '\t']);
        let (inline_raw, key_comment, unclosed_quote) = strip_comment(value_part);
        let inline_raw = inline_raw.trim().to_string();

        let end_line = collect_body(content, &lines, i + 1, closing, inline_raw.is_empty());
        let (mut prop, entry_error, extra_comments) = parse_entry(
            content,
            &lines,
            i,
            end_line,
            &key,
            complex_key,
            &inline_raw,
            unclosed_quote,
        );
        if let Some(msg) = entry_error {
            set_error(&mut error, msg);
        }
        // 重复 key 的后续项只读，值降级为原文文本。
        if seen_keys.contains(&key) {
            prop.editable = false;
            prop.value = if prop.raw.is_empty() {
                PropValue::Null
            } else {
                PropValue::Text(prop.raw.clone())
            };
        } else {
            seen_keys.push(key);
        }
        entries.push(Entry {
            prop,
            start_line: i,
            end_line,
            colon_idx,
            key_comment,
            extra_comments,
        });
        i = end_line;
    }

    // 坏 YAML：全部只读。
    if error.is_some() {
        for entry in &mut entries {
            entry.prop.editable = false;
        }
    }

    Doc {
        has_frontmatter: true,
        closing_line: Some(closing),
        lines,
        entries,
        error,
    }
}

/// 收集 key 行之后属于该条目的行：缩进行；空值时还包括同缩进的块列表
/// item 行（`- item` 与 key 同列）。中间的空行/注释行仅当其后仍有属于
/// 本条目的行时才并入（这样条目之后的独立注释不会被吞掉）。
fn collect_body(
    content: &str,
    lines: &[LineInfo],
    start: usize,
    closing: usize,
    allow_dash: bool,
) -> usize {
    let belongs = |idx: usize| -> bool {
        let line = lines[idx].content(content);
        if is_blank_or_comment(line) {
            return false;
        }
        if is_indented(line) {
            return true;
        }
        allow_dash && is_dash_item(line.trim())
    };
    let mut end = start;
    let mut j = start;
    while j < closing {
        let line = lines[j].content(content);
        if belongs(j) {
            j += 1;
            end = j;
        } else if is_blank_or_comment(line) {
            // 向后看：空行/注释之后若仍有属于本条目的行，则一并并入。
            let mut k = j;
            while k < closing && is_blank_or_comment(lines[k].content(content)) {
                k += 1;
            }
            if k < closing && belongs(k) {
                j = k;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    end
}

/// 在 key 行中找冒号分隔符，返回 (key, 冒号字节下标, 是否复杂 key)。
/// 支持引号 key（`"my key": v`）；冒号须位于行尾或其后为空格/tab
/// （`key:value` 不是映射）。流式结构中的冒号（`{a: b}: v`）不算分隔符。
fn find_key_separator(line: &str) -> Option<(String, usize, bool)> {
    let bytes = line.as_bytes();
    if line.starts_with('"') || line.starts_with('\'') {
        let (decoded, consumed) = parse_quoted(line).ok()?;
        let mut j = consumed;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
        if j < bytes.len()
            && bytes[j] == b':'
            && (j + 1 == bytes.len() || bytes[j + 1] == b' ' || bytes[j + 1] == b'\t')
        {
            let complex = decoded.is_empty() || decoded.contains([':', '\n', '\r']);
            return Some((decoded, j, complex));
        }
        return None;
    }
    let mut depth = 0i32;
    let mut prev = '\0';
    for (idx, c) in line.char_indices() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            '#' if depth == 0 && (prev == ' ' || prev == '\t') => return None,
            ':' if depth == 0 => {
                let after = idx + 1;
                if after == line.len() || bytes[after] == b' ' || bytes[after] == b'\t' {
                    let key = line[..idx].trim().to_string();
                    if key.is_empty() {
                        return None;
                    }
                    let complex = is_complex_key(&key);
                    return Some((key, idx, complex));
                }
            }
            _ => {}
        }
        prev = c;
    }
    None
}

/// 复杂 key（流式结构/指示符开头/含冒号等）：只读，set/remove 拒绝。
fn is_complex_key(key: &str) -> bool {
    if key.contains(':') || key.contains(" #") {
        return true;
    }
    match key.chars().next() {
        Some(c) if "[]{},&*!|>'\"%@`#".contains(c) => true,
        _ => {
            key == "-"
                || key == "?"
                || key.starts_with("- ")
                || key.starts_with("? ")
                || key.starts_with(": ")
        }
    }
}

/// 条目分类结果。
enum Class {
    Editable(PropType, PropValue, String),
    Readonly(PropType, PropValue, String),
    Error(PropType, PropValue, String, String),
}

/// 解析一条属性（key 行 + 其 body 行），返回 (Property, 错误说明, 块内注释)。
#[allow(clippy::too_many_arguments)]
fn parse_entry(
    content: &str,
    lines: &[LineInfo],
    key_line: usize,
    end_line: usize,
    key: &str,
    complex_key: bool,
    inline_raw: &str,
    unclosed_quote: bool,
) -> (Property, Option<String>, Vec<ExtraComment>) {
    let body: Vec<(usize, &str)> = (key_line + 1..end_line)
        .map(|idx| (idx, lines[idx].content(content)))
        .collect();
    let body_content: Vec<(usize, &str)> = body
        .iter()
        .copied()
        .filter(|(_, l)| !is_blank_or_comment(l))
        .collect();
    let has_body = !body_content.is_empty();
    let line_no = key_line + 1;

    let raw_with_body = |inline: &str| -> String {
        let body_text = body.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
        if inline.is_empty() {
            body_text
        } else if body_text.is_empty() {
            inline.to_string()
        } else {
            format!("{}\n{}", inline, body_text)
        }
    };
    let fallback_ty = if is_tags_key(key) {
        PropType::Tags
    } else if is_aliases_key(key) {
        PropType::Aliases
    } else {
        PropType::Text
    };

    // tab 缩进（块标量内容除外，其内容行可含 tab）。
    let block_scalar = is_block_scalar_header(inline_raw).is_some();
    if !block_scalar {
        for (idx, l) in &body {
            if !l.trim().is_empty() && has_tab_indent(l) {
                let raw = raw_with_body(inline_raw);
                let prop = Property {
                    key: key.to_string(),
                    ty: fallback_ty,
                    value: PropValue::Text(raw.clone()),
                    raw,
                    editable: false,
                };
                return (
                    prop,
                    Some(format!("第 {} 行 YAML 语法错误：不能用 tab 缩进", idx + 1)),
                    Vec::new(),
                );
            }
        }
    }

    let mut extra_comments: Vec<ExtraComment> = Vec::new();
    let class = classify(
        key,
        inline_raw,
        unclosed_quote,
        &body,
        &body_content,
        has_body,
        line_no,
        &raw_with_body,
        fallback_ty,
        &mut extra_comments,
    );

    let (ty, value, raw, editable, error) = match class {
        Class::Editable(ty, value, raw) => (ty, value, raw, true, None),
        Class::Readonly(ty, value, raw) => (ty, value, raw, false, None),
        Class::Error(ty, value, raw, msg) => (ty, value, raw, false, Some(msg)),
    };
    let (value, editable) = if complex_key {
        (
            if raw.is_empty() {
                PropValue::Null
            } else {
                PropValue::Text(raw.clone())
            },
            false,
        )
    } else {
        (value, editable)
    };
    (
        Property {
            key: key.to_string(),
            ty,
            value,
            raw,
            editable,
        },
        error,
        extra_comments,
    )
}

/// 对条目值做保守分类：可编辑 / 只读复杂结构 / 语法错误。
/// 判定原则：真实 YAML 解析器会报错的写法 → Error；合法但超出
/// Properties 表达能力的结构 → Readonly。
#[allow(clippy::too_many_arguments)]
fn classify(
    key: &str,
    inline_raw: &str,
    unclosed_quote: bool,
    body: &[(usize, &str)],
    body_content: &[(usize, &str)],
    has_body: bool,
    line_no: usize,
    raw_with_body: &dyn Fn(&str) -> String,
    fallback_ty: PropType,
    extra_comments: &mut Vec<ExtraComment>,
) -> Class {
    let readonly_raw = |ty: PropType| -> Class {
        let raw = raw_with_body(inline_raw);
        let value = if raw.is_empty() {
            PropValue::Null
        } else {
            PropValue::Text(raw.clone())
        };
        Class::Readonly(ty, value, raw)
    };
    let error = |msg: String| -> Class {
        let raw = raw_with_body(inline_raw);
        Class::Error(
            fallback_ty,
            PropValue::Text(raw.clone()),
            raw,
            format!("第 {} 行 YAML 语法错误：{}", line_no, msg),
        )
    };

    // 空值：无 body → Null；有 body → 块列表或嵌套结构。
    if inline_raw.is_empty() {
        if !has_body {
            let (ty, value) = empty_value(key);
            return Class::Editable(ty, value, String::new());
        }
        return classify_block(key, body, body_content, raw_with_body, extra_comments);
    }

    // 块标量 | / >（含 |-、>+、|2 等修饰）：只读。
    if is_block_scalar_header(inline_raw).is_some() {
        return readonly_raw(fallback_ty);
    }
    if inline_raw.starts_with('|') || inline_raw.starts_with('>') {
        return error("块标量头部不正确".to_string());
    }

    // 锚点 / 别名 / 标签 / 流式 map / 保留指示符：只读（流式 map 未闭合为错误）。
    let first = inline_raw.chars().next().unwrap();
    if "&*!%@`".contains(first) {
        if unclosed_quote && !has_body {
            return error("引号未闭合".to_string());
        }
        return readonly_raw(fallback_ty);
    }
    if first == '{' {
        match find_flow_close(inline_raw, '{', '}') {
            Some(close) if inline_raw[close + 1..].trim().is_empty() => {
                return readonly_raw(fallback_ty);
            }
            Some(_) => return error("流式映射后有多余内容".to_string()),
            None if has_body => return readonly_raw(fallback_ty), // 多行流式 map
            None => return error("流式映射未闭合".to_string()),
        }
    }

    // 引号标量。
    if first == '"' || first == '\'' {
        if has_body {
            // 多行引号标量或引号后跟续行：复杂结构只读；始终不闭合为错误。
            let combined = raw_with_body(inline_raw);
            if quote_closes_in(&combined) {
                return readonly_raw(fallback_ty);
            }
            return error("引号未闭合".to_string());
        }
        return match parse_quoted_scalar(inline_raw) {
            Ok(decoded) => {
                let (ty, value) = scalar_typed_value(key, inline_raw, Some(&decoded));
                Class::Editable(ty, value, inline_raw.to_string())
            }
            Err(msg) => error(msg),
        };
    }

    // 行内列表（链接 [[..]] 除外，先判链接）。
    if first == '[' && link_inner(inline_raw).is_none() {
        if has_body {
            // 多行流式列表只读；始终不闭合为错误。
            let combined = raw_with_body(inline_raw);
            if flow_balanced(&combined) {
                return readonly_raw(list_ty(key));
            }
            return error("行内列表未闭合".to_string());
        }
        return match parse_inline_list(inline_raw) {
            Ok(items) => {
                Class::Editable(list_ty(key), PropValue::List(items), inline_raw.to_string())
            }
            Err(ListError::Complex) => readonly_raw(list_ty(key)),
            Err(ListError::Syntax(msg)) => error(msg),
        };
    }

    // 裸标量：先做 YAML 合法性检查。
    if let Some(msg) = plain_scalar_error(inline_raw) {
        if has_body {
            // 有续行时整体视为复杂结构只读，不轻易判死。
            return readonly_raw(fallback_ty);
        }
        return error(msg);
    }
    if unclosed_quote && !has_body {
        return error("引号未闭合".to_string());
    }
    if has_body {
        // 裸标量 + 缩进续行（折叠标量/嵌套）：只读。
        return readonly_raw(fallback_ty);
    }
    let (ty, value) = scalar_typed_value(key, inline_raw, None);
    Class::Editable(ty, value, inline_raw.to_string())
}

/// 空值 + body：块列表（可编辑）/ 嵌套 map 与续行（只读）/ 混排（错误）。
fn classify_block(
    key: &str,
    body: &[(usize, &str)],
    body_content: &[(usize, &str)],
    raw_with_body: &dyn Fn(&str) -> String,
    extra_comments: &mut Vec<ExtraComment>,
) -> Class {
    let fallback_ty = if is_tags_key(key) {
        PropType::Tags
    } else if is_aliases_key(key) {
        PropType::Aliases
    } else {
        PropType::Text
    };
    let readonly = |ty: PropType| -> Class {
        let raw = raw_with_body("");
        Class::Readonly(ty, PropValue::Text(raw.clone()), raw)
    };

    let (first_idx, first_line) = body_content[0];
    if !is_dash_item(first_line.trim()) {
        // 嵌套 map / 缩进标量续行：只读。
        return readonly(fallback_ty);
    }
    let dash_indent = indent_width(first_line);

    // 校验其余行：同缩进 item 可编辑；更深缩进为续行/嵌套（只读）；
    // 同级或更浅的非 item 行与列表混排是语法错误。
    for (idx, line) in &body_content[1..] {
        let indent = indent_width(line);
        if is_dash_item(line.trim()) {
            if indent > dash_indent {
                return readonly(list_ty(key));
            }
            if indent < dash_indent {
                let raw = raw_with_body("");
                return Class::Error(
                    list_ty(key),
                    PropValue::Text(raw.clone()),
                    raw,
                    format!("第 {} 行 YAML 语法错误：块列表缩进不一致", idx + 1),
                );
            }
        } else if indent > dash_indent {
            return readonly(list_ty(key));
        } else {
            let raw = raw_with_body("");
            return Class::Error(
                list_ty(key),
                PropValue::Text(raw.clone()),
                raw,
                format!("第 {} 行 YAML 语法错误：块列表与映射混排", idx + 1),
            );
        }
    }
    let _ = first_idx;

    // 逐项解析 item，并收集块内注释（独立注释行 + item 行尾注释）。
    let mut items: Vec<String> = Vec::new();
    let mut item_raws: Vec<String> = Vec::new();
    for (idx, line) in body {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            extra_comments.push(ExtraComment {
                standalone: true,
                text: trimmed.to_string(),
            });
            continue;
        }
        // item 行：去掉 `-` 前缀。
        let after_dash = trimmed[1..].trim_start_matches([' ', '\t']);
        let (item_raw, comment, unclosed) = strip_comment(after_dash);
        let item_raw = item_raw.trim().to_string();
        if let Some(comment) = comment {
            extra_comments.push(ExtraComment {
                standalone: false,
                text: comment,
            });
        }
        if unclosed {
            let raw = raw_with_body("");
            return Class::Error(
                list_ty(key),
                PropValue::Text(raw.clone()),
                raw,
                format!("第 {} 行 YAML 语法错误：引号未闭合", idx + 1),
            );
        }
        match parse_list_item(&item_raw) {
            Ok(item) => {
                items.push(item);
                item_raws.push(if item_raw.is_empty() {
                    "\"\"".to_string()
                } else {
                    item_raw
                });
            }
            Err(ListError::Complex) => {
                extra_comments.clear();
                return readonly(list_ty(key));
            }
            Err(ListError::Syntax(msg)) => {
                let raw = raw_with_body("");
                return Class::Error(
                    list_ty(key),
                    PropValue::Text(raw.clone()),
                    raw,
                    format!("第 {} 行 YAML 语法错误：{}", idx + 1, msg),
                );
            }
        }
    }
    let raw = format!("[{}]", item_raws.join(", "));
    Class::Editable(list_ty(key), PropValue::List(items), raw)
}

fn empty_value(key: &str) -> (PropType, PropValue) {
    if is_tags_key(key) {
        (PropType::Tags, PropValue::List(Vec::new()))
    } else if is_aliases_key(key) {
        (PropType::Aliases, PropValue::List(Vec::new()))
    } else {
        (PropType::Text, PropValue::Null)
    }
}

fn list_ty(key: &str) -> PropType {
    if is_tags_key(key) {
        PropType::Tags
    } else if is_aliases_key(key) {
        PropType::Aliases
    } else {
        PropType::List
    }
}

fn is_tags_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag")
}

fn is_aliases_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("aliases") || key.eq_ignore_ascii_case("alias")
}

/// 标量按类型定值。`decoded` 为引号标量的解码文本；None 为裸标量。
fn scalar_typed_value(key: &str, raw: &str, decoded: Option<&str>) -> (PropType, PropValue) {
    // tags/aliases 的标量值规范化为单元素列表（空值为空列表）。
    if is_tags_key(key) || is_aliases_key(key) {
        let ty = list_ty(key);
        if decoded.is_none() && is_null_str(raw) {
            return (ty, PropValue::List(Vec::new()));
        }
        let item = decoded.unwrap_or(raw).to_string();
        return (ty, PropValue::List(vec![item]));
    }
    if let Some(text) = decoded {
        if let Some(inner) = link_inner(text) {
            return (PropType::Link, PropValue::Link(inner));
        }
        return (PropType::Text, PropValue::Text(text.to_string()));
    }
    if is_null_str(raw) {
        return (PropType::Text, PropValue::Null);
    }
    if let Some(inner) = link_inner(raw) {
        return (PropType::Link, PropValue::Link(inner));
    }
    if let Some(b) = parse_bool(raw) {
        return (PropType::Checkbox, PropValue::Bool(b));
    }
    if is_valid_date(raw) {
        return (PropType::Date, PropValue::Date(raw.to_string()));
    }
    if is_valid_datetime(raw) {
        return (PropType::Datetime, PropValue::DateTime(raw.to_string()));
    }
    if is_number_str(raw) {
        let n: f64 = raw.parse().unwrap_or(0.0);
        return (PropType::Number, PropValue::Number(n));
    }
    (PropType::Text, PropValue::Text(raw.to_string()))
}

/// 裸标量合法性：返回错误说明（真实 YAML 解析器会拒绝的写法）。
fn plain_scalar_error(v: &str) -> Option<String> {
    if v == "-"
        || v == "?"
        || v == ":"
        || v.starts_with("- ")
        || v.starts_with("? ")
        || v.starts_with(": ")
        || v.starts_with("-\t")
    {
        return Some("裸标量不能以 -、?、: 加空格开头".to_string());
    }
    if v.contains(": ") || v.contains(":\t") || v.ends_with(':') {
        return Some("裸标量中不能包含「: 」，含冒号的文本请加引号".to_string());
    }
    None
}

/// 块标量头部：`|`/`>` 后可跟 chomping/缩进指示符（`|-`、`>+`、`|2`、`|-2`）。
fn is_block_scalar_header(v: &str) -> Option<()> {
    let mut chars = v.chars();
    match chars.next() {
        Some('|') | Some('>') => {}
        _ => return None,
    }
    let rest: String = chars.collect();
    let rest = rest.trim();
    if rest.is_empty() {
        return Some(());
    }
    // 允许 [+-]?[0-9]? 或 [0-9][+-]? 的组合。
    let ok = rest
        .chars()
        .all(|c| c == '+' || c == '-' || c.is_ascii_digit())
        && rest.chars().filter(|c| *c == '+' || *c == '-').count() <= 1
        && rest.chars().filter(|c| c.is_ascii_digit()).count() <= 1
        && rest.len() <= 2;
    if ok {
        Some(())
    } else {
        None
    }
}

enum ListError {
    /// 合法但复杂的 item（嵌套结构/锚点/map 等）：整项只读。
    Complex,
    /// 语法错误：整体坏 YAML。
    Syntax(String),
}

/// 解析行内列表 `[a, "b, c", 'd']` 为字符串 item 列表。
fn parse_inline_list(v: &str) -> Result<Vec<String>, ListError> {
    let close = match find_flow_close(v, '[', ']') {
        Some(c) => c,
        None => return Err(ListError::Syntax("行内列表未闭合".to_string())),
    };
    if !v[close + 1..].trim().is_empty() {
        return Err(ListError::Syntax("行内列表后有多余内容".to_string()));
    }
    let inner = &v[1..close];
    if inner.trim().is_empty() {
        return Ok(Vec::new());
    }
    let segments = split_flow(inner);
    let mut items = Vec::new();
    for (n, seg) in segments.iter().enumerate() {
        let seg = seg.trim();
        if seg.is_empty() {
            // 允许尾随逗号 [a, b,]，中间空项是语法错误。
            if n == segments.len() - 1 {
                continue;
            }
            return Err(ListError::Syntax("行内列表有空项".to_string()));
        }
        items.push(parse_list_item(seg)?);
    }
    Ok(items)
}

/// 解析单个列表 item（行内/块列表共用）为字符串。
fn parse_list_item(seg: &str) -> Result<String, ListError> {
    if seg.is_empty() {
        return Ok(String::new());
    }
    let first = seg.chars().next().unwrap();
    if first == '"' || first == '\'' {
        return parse_quoted_scalar(seg).map_err(ListError::Syntax);
    }
    if let Some(inner) = link_inner(seg) {
        return Ok(format!("[[{}]]", inner));
    }
    // 嵌套流式结构、锚点/别名/标签、块标量、map item：复杂只读。
    if "[{&*!|>%@`".contains(first)
        || seg.contains(['[', ']', '{', '}'])
        || seg.contains(": ")
        || seg.ends_with(':')
        || seg.starts_with("- ")
    {
        return Err(ListError::Complex);
    }
    if is_null_str(seg) {
        return Ok(String::new());
    }
    Ok(seg.to_string())
}

/// 在流式结构中找与开头配对的闭合括号字节下标（尊重引号与嵌套）。
fn find_flow_close(v: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut prev_nonspace: Option<char> = None;
    let chars: Vec<(usize, char)> = v.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (idx, c) = chars[i];
        match quote {
            Some('\'') => {
                if c == '\'' {
                    if i + 1 < chars.len() && chars[i + 1].1 == '\'' {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            Some('"') => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    quote = None;
                }
            }
            _ => {
                if (c == '"' || c == '\'')
                    && matches!(
                        prev_nonspace,
                        None | Some('[') | Some('{') | Some(',') | Some(':')
                    )
                {
                    quote = Some(c);
                } else if c == open {
                    depth += 1;
                } else if c == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(idx);
                    }
                    if depth < 0 {
                        return None;
                    }
                }
                if !c.is_whitespace() {
                    prev_nonspace = Some(c);
                }
            }
        }
        i += 1;
    }
    None
}

/// 多行文本中流式括号是否配平（用于多行流式列表判定只读 vs 错误）。
fn flow_balanced(v: &str) -> bool {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let chars: Vec<char> = v.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some('\'') => {
                if c == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            Some('"') => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    quote = None;
                }
            }
            _ => match c {
                '"' | '\'' => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    depth == 0 && quote.is_none()
}

/// 多行引号标量是否在文本内闭合。
fn quote_closes_in(v: &str) -> bool {
    let first = match v.chars().next() {
        Some(c) => c,
        None => return false,
    };
    parse_quoted(v).is_ok() && (first == '"' || first == '\'')
}

/// 按顶层逗号切分流式列表内部文本（尊重引号与嵌套括号）。
fn split_flow(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut prev_nonspace: Option<char> = None;
    let mut start = 0usize;
    let chars: Vec<(usize, char)> = inner.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (idx, c) = chars[i];
        match quote {
            Some('\'') => {
                if c == '\'' {
                    if i + 1 < chars.len() && chars[i + 1].1 == '\'' {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            Some('"') => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    quote = None;
                }
            }
            _ => {
                if (c == '"' || c == '\'')
                    && matches!(
                        prev_nonspace,
                        None | Some('[') | Some('{') | Some(',') | Some(':')
                    )
                {
                    quote = Some(c);
                } else if c == '[' || c == '{' {
                    depth += 1;
                } else if c == ']' || c == '}' {
                    depth -= 1;
                } else if c == ',' && depth == 0 {
                    parts.push(inner[start..idx].to_string());
                    start = idx + 1;
                    prev_nonspace = Some(',');
                    i += 1;
                    continue;
                }
                if !c.is_whitespace() {
                    prev_nonspace = Some(c);
                }
            }
        }
        i += 1;
    }
    parts.push(inner[start..].to_string());
    parts
}

/// 分离行尾注释：裸标量中 ` #...` 起为注释，引号内 `#` 不算，
/// 词内 `#`（如 `a#b`、`[[a#b]]`）不算。引号只在标量开头或流式结构
/// 内部（`[`/`{`/`,`/`:` 之后）才开启引号区，裸标量中的撇号
/// （`don't`）不误判。返回 (值文本 trim 后, 注释含 `#`, 引号是否未闭合)。
fn strip_comment(s: &str) -> (String, Option<String>, bool) {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let mut prev: Option<char> = None;
    let mut prev_nonspace: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let (idx, c) = chars[i];
        match quote {
            Some('\'') => {
                if c == '\'' {
                    if i + 1 < chars.len() && chars[i + 1].1 == '\'' {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            Some('"') => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    quote = None;
                }
            }
            _ => {
                if c == '#' && matches!(prev, None | Some(' ') | Some('\t')) {
                    return (
                        s[..idx].trim_end().to_string(),
                        Some(s[idx..].to_string()),
                        false,
                    );
                }
                if (c == '"' || c == '\'')
                    && (prev_nonspace.is_none()
                        || (depth > 0
                            && matches!(
                                prev_nonspace,
                                Some('[') | Some('{') | Some(',') | Some(':')
                            )))
                {
                    quote = Some(c);
                } else if c == '[' || c == '{' {
                    depth += 1;
                } else if c == ']' || c == '}' {
                    depth -= 1;
                }
                if !c.is_whitespace() {
                    prev_nonspace = Some(c);
                }
            }
        }
        prev = Some(c);
        i += 1;
    }
    (s.trim_end().to_string(), None, quote.is_some())
}

/// 解析开头的引号标量，返回 (解码文本, 消费的字节数)。
fn parse_quoted(s: &str) -> Result<(String, usize), String> {
    let mut chars = s.char_indices();
    let (_, first) = chars.next().ok_or("空值")?;
    let mut out = String::new();
    match first {
        '\'' => {
            let mut iter = chars.peekable();
            while let Some((idx, c)) = iter.next() {
                if c == '\'' {
                    if let Some((_, '\'')) = iter.peek() {
                        iter.next();
                        out.push('\'');
                    } else {
                        return Ok((out, idx + 1));
                    }
                } else {
                    out.push(c);
                }
            }
            Err("单引号未闭合".to_string())
        }
        '"' => {
            let mut iter = chars.peekable();
            while let Some((idx, c)) = iter.next() {
                match c {
                    '"' => return Ok((out, idx + 1)),
                    '\\' => {
                        let (_, esc) = iter.next().ok_or_else(|| "双引号未闭合".to_string())?;
                        match esc {
                            '0' => out.push('\0'),
                            'a' => out.push('\u{7}'),
                            'b' => out.push('\u{8}'),
                            't' | '\t' => out.push('\t'),
                            'n' => out.push('\n'),
                            'v' => out.push('\u{b}'),
                            'f' => out.push('\u{c}'),
                            'r' => out.push('\r'),
                            'e' => out.push('\u{1b}'),
                            '"' => out.push('"'),
                            '/' => out.push('/'),
                            '\\' => out.push('\\'),
                            ' ' => out.push(' '),
                            '_' => out.push('\u{a0}'),
                            'N' => out.push('\u{85}'),
                            'L' => out.push('\u{2028}'),
                            'P' => out.push('\u{2029}'),
                            'x' | 'u' | 'U' => {
                                let digits = match esc {
                                    'x' => 2,
                                    'u' => 4,
                                    _ => 8,
                                };
                                let mut code: u32 = 0;
                                for _ in 0..digits {
                                    let (_, h) = iter
                                        .next()
                                        .ok_or_else(|| "双引号转义不完整".to_string())?;
                                    let d = h
                                        .to_digit(16)
                                        .ok_or_else(|| "双引号转义不正确".to_string())?;
                                    code = code * 16 + d;
                                }
                                let ch = char::from_u32(code)
                                    .ok_or_else(|| "双引号转义不正确".to_string())?;
                                out.push(ch);
                            }
                            _ => return Err("双引号转义不正确".to_string()),
                        }
                    }
                    _ => out.push(c),
                }
            }
            Err("双引号未闭合".to_string())
        }
        _ => Err("不是引号标量".to_string()),
    }
}

/// 解析完整引号标量（引号后只能有空白）。
fn parse_quoted_scalar(s: &str) -> Result<String, String> {
    let (decoded, consumed) = parse_quoted(s)?;
    if s[consumed..].trim().is_empty() {
        Ok(decoded)
    } else {
        Err("引号标量后有多余内容".to_string())
    }
}

fn is_null_str(v: &str) -> bool {
    matches!(v, "" | "~" | "null" | "Null" | "NULL")
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

/// 数字字面量：`[+-]?(整数[.小数?]|.小数)([eE][+-]?整数)?`。
fn is_number_str(v: &str) -> bool {
    let s = v.strip_prefix(['+', '-']).unwrap_or(v);
    if s.is_empty() {
        return false;
    }
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(pos) => (&s[..pos], Some(&s[pos + 1..])),
        None => (s, None),
    };
    if let Some(exp) = exp {
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if exp.is_empty() || !exp.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    match mantissa.split_once('.') {
        Some((int_part, frac_part)) => {
            let int_ok = !int_part.is_empty() && int_part.bytes().all(|b| b.is_ascii_digit());
            let frac_ok = !frac_part.is_empty() && frac_part.bytes().all(|b| b.is_ascii_digit());
            // "1." 与 ".5" 合法，"." 不合法。
            (int_ok || int_part.is_empty())
                && (frac_ok || frac_part.is_empty())
                && (int_ok || frac_ok)
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    }
}

fn is_leap_year(y: u32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// 合法日期 `YYYY-MM-DD`（含闰年校验）。
fn is_valid_date(v: &str) -> bool {
    let b = v.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = &v[range];
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = match (num(0..4), num(5..7), num(8..10)) {
        (Some(y), Some(m), Some(d)) => (y, m, d),
        _ => return false,
    };
    (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m)
}

/// 合法日期时间：`YYYY-MM-DDTHH:MM[:SS[.小数]][Z|±HH:MM|±HHMM|±HH]`，
/// 分隔符可为小写 `t`，时区可为小写 `z`。
fn is_valid_datetime(v: &str) -> bool {
    let b = v.as_bytes();
    if b.len() < 16 || (b[10] != b'T' && b[10] != b't') {
        return false;
    }
    if !is_valid_date(&v[..10]) {
        return false;
    }
    let rest = &v[11..];
    let rb = rest.as_bytes();
    let two_digits = |pos: usize| -> Option<u32> {
        let part = rest.get(pos..pos + 2)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    // HH:MM
    let (hour, minute) = match (two_digits(0), two_digits(3)) {
        (Some(h), Some(m)) if rb.get(2) == Some(&b':') => (h, m),
        _ => return false,
    };
    if hour > 23 || minute > 59 {
        return false;
    }
    let mut pos = 5usize;
    // 可选 :SS
    if rb.get(pos) == Some(&b':') {
        match two_digits(pos + 1) {
            Some(sec) if sec <= 59 => pos += 3,
            _ => return false,
        }
    }
    // 可选小数秒
    if rb.get(pos) == Some(&b'.') {
        let start = pos + 1;
        let mut end = start;
        while end < rb.len() && rb[end].is_ascii_digit() {
            end += 1;
        }
        if end == start {
            return false;
        }
        pos = end;
    }
    // 可选时区
    if pos == rb.len() {
        return true;
    }
    match rb[pos] {
        b'Z' | b'z' => pos + 1 == rb.len(),
        b'+' | b'-' => {
            let tz = &rest[pos + 1..];
            let tb = tz.as_bytes();
            let (tz_hour, tz_minute) = if tb.len() == 2 {
                match tz.parse::<u32>() {
                    Ok(h) if tz.bytes().all(|c| c.is_ascii_digit()) => (h, 0),
                    _ => return false,
                }
            } else if tb.len() == 4 {
                match (tz[..2].parse::<u32>(), tz[2..].parse::<u32>()) {
                    (Ok(h), Ok(m)) if tz.bytes().all(|c| c.is_ascii_digit()) => (h, m),
                    _ => return false,
                }
            } else if tb.len() == 5 && tb[2] == b':' {
                match (tz[..2].parse::<u32>(), tz[3..].parse::<u32>()) {
                    (Ok(h), Ok(m))
                        if tz[..2].bytes().all(|c| c.is_ascii_digit())
                            && tz[3..].bytes().all(|c| c.is_ascii_digit()) =>
                    {
                        (h, m)
                    }
                    _ => return false,
                }
            } else {
                return false;
            };
            tz_hour < 14 || (tz_hour == 14 && tz_minute == 0)
        }
        _ => false,
    }
}

fn normalize_datetime(v: &str) -> String {
    let mut out = v.to_string();
    out.replace_range(10..11, "T");
    if out.ends_with('z') {
        let len = out.len();
        out.replace_range(len - 1..len, "Z");
    }
    out
}

/// `[[目标]]` 链接的内部文本（trim 后）；不是链接返回 None。
fn link_inner(v: &str) -> Option<String> {
    let inner = v.strip_prefix("[[")?.strip_suffix("]]")?;
    if inner.contains(['[', ']', '\n', '\r']) {
        return None;
    }
    let inner = inner.trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn format_number_display(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    // 最短往返表示，但长小数（rollup 完成率 66.666…）截到 4 位显示。
    if n.fract() != 0.0 && n.abs() < 100_000.0 {
        let text = format!("{n:.4}");
        return text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    format!("{}", n)
}

/// 数字规范化：去 `+` 号与整数部分前导零，保留小数/指数原文（保精度）。
fn normalize_number(v: &str) -> String {
    let (sign, rest) = if let Some(r) = v.strip_prefix('-') {
        ("-", r)
    } else if let Some(r) = v.strip_prefix('+') {
        ("", r)
    } else {
        ("", v)
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, ""),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    let int_trimmed = int_part.trim_start_matches('0');
    let int_out = if int_trimmed.is_empty() {
        if int_part.is_empty() {
            ""
        } else {
            "0"
        }
    } else {
        int_trimmed
    };
    let mut out = format!("{}{}", sign, int_out);
    if let Some(frac) = frac_part {
        out.push('.');
        out.push_str(frac);
    }
    out.push_str(exp);
    out
}

/// 双引号转义。
fn quote_double(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 其他 YAML 解析器会当作非字符串的类型字面量（需加引号保字符串）。
fn looks_typed(v: &str) -> bool {
    if is_null_str(v)
        || parse_bool(v).is_some()
        || is_number_str(v)
        || is_valid_date(v)
        || is_valid_datetime(v)
        || link_inner(v).is_some()
    {
        return true;
    }
    let lower = v.to_ascii_lowercase();
    if matches!(lower.as_str(), ".inf" | "-.inf" | "+.inf" | ".nan") {
        return true;
    }
    // 十六进制/八进制/下划线数字。
    let unsigned = lower.strip_prefix(['+', '-']).unwrap_or(&lower);
    if let Some(hex) = unsigned.strip_prefix("0x") {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(oct) = unsigned.strip_prefix("0o") {
        return !oct.is_empty() && oct.bytes().all(|b| (b'0'..=b'7').contains(&b));
    }
    unsigned.contains('_')
        && unsigned
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'_' || b == b'.')
}

/// 文本标量是否需要加引号（`flow` 为行内列表 item 上下文）。
fn needs_quote(s: &str, flow: bool) -> bool {
    if s.is_empty() || s.trim() != s {
        return true;
    }
    if s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}') {
        return true;
    }
    if looks_typed(s) || s == "---" || s == "..." {
        return true;
    }
    if s.contains(": ") || s.contains(":\t") || s.ends_with(':') || s.contains(" #") {
        return true;
    }
    if flow && s.contains([',', '[', ']', '{', '}']) {
        return true;
    }
    match s.chars().next() {
        Some(c) if "[]{},&*!|>'\"%@`#".contains(c) => true,
        _ => {
            s == "-"
                || s == "?"
                || s == ":"
                || s.starts_with("- ")
                || s.starts_with("? ")
                || s.starts_with(": ")
        }
    }
}

/// 格式化字符串标量：能裸写则裸写，否则双引号。
fn format_scalar(s: &str, flow: bool) -> String {
    if needs_quote(s, flow) {
        quote_double(s)
    } else {
        s.to_string()
    }
}

/// set/remove 的 key 合法性：非空、不含冒号/换行等会破坏 YAML 的字符。
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.trim() != key {
        return Err("属性名不能为空且不能带首尾空格".to_string());
    }
    if key.contains([':', '\n', '\r', '\t'])
        || key.contains(" #")
        || key.chars().any(|c| (c as u32) < 0x20)
    {
        return Err(format!("属性名不合法：「{}」", key));
    }
    if is_complex_key(key) {
        return Err(format!("属性名不合法：「{}」", key));
    }
    Ok(())
}

/// 校验 set 的 YAML 值文本：单行、可解析的标量/行内列表/链接；
/// 复杂结构与行尾注释拒绝（避免写出只读或含糊的行）。
fn validate_yaml_value(yaml_value: &str) -> Result<String, String> {
    if yaml_value.contains(['\n', '\r']) {
        return Err("属性值不能包含换行".to_string());
    }
    let v = yaml_value.trim();
    if v.is_empty() {
        return Ok(String::new());
    }
    let (stripped, comment, unclosed) = strip_comment(v);
    if comment.is_some() {
        return Err("属性值不能包含行尾注释".to_string());
    }
    if unclosed {
        return Err("属性值引号未闭合".to_string());
    }
    let v = stripped.trim();
    let first = v.chars().next().unwrap();
    if "|>&*!{%@`".contains(first) {
        return Err("属性值是复杂 YAML 结构，不能就地写入".to_string());
    }
    if first == '"' || first == '\'' {
        parse_quoted_scalar(v).map_err(|msg| format!("属性值不正确：{}", msg))?;
    } else if first == '[' && link_inner(v).is_none() {
        match parse_inline_list(v) {
            Ok(_) => {}
            Err(ListError::Complex) => {
                return Err("属性值包含复杂 YAML 结构，不能就地写入".to_string());
            }
            Err(ListError::Syntax(msg)) => {
                return Err(format!("属性值不正确：{}", msg));
            }
        }
    } else if let Some(msg) = plain_scalar_error(v) {
        return Err(format!("属性值不正确：{}", msg));
    }
    Ok(v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop<'a>(parsed: &'a ParsedFrontmatter, key: &str) -> &'a Property {
        parsed
            .properties
            .iter()
            .find(|p| p.key == key)
            .unwrap_or_else(|| panic!("找不到属性 {}", key))
    }

    #[test]
    fn no_frontmatter_cases() {
        for content in [
            "",
            "# 标题\n正文\n",
            "---\n没有 closing fence\n",
            "---",
            " ---\na: 1\n---\n",
        ] {
            let parsed = parse_properties(content);
            assert!(!parsed.has_frontmatter, "content={:?}", content);
            assert!(parsed.properties.is_empty());
            assert!(parsed.error.is_none());
        }
    }

    #[test]
    fn basic_scalars_and_types() {
        let content = "---\ntitle: 你好世界\ncount: -3.5\ndone: True\ndue: 2026-12-23\nat: 2026-12-23T10:30:00+08:00\nempty:\nnothing: ~\nquoted: \"123\"\nsingle: 'it''s'\nlink: \"[[目标笔记]]\"\nbare_link: [[另一篇|别名]]\n---\n正文\n";
        let parsed = parse_properties(content);
        assert!(parsed.has_frontmatter);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert_eq!(
            prop(&parsed, "title").value,
            PropValue::Text("你好世界".into())
        );
        assert_eq!(prop(&parsed, "title").ty, PropType::Text);
        assert_eq!(prop(&parsed, "count").value, PropValue::Number(-3.5));
        assert_eq!(prop(&parsed, "count").ty, PropType::Number);
        assert_eq!(prop(&parsed, "done").value, PropValue::Bool(true));
        assert_eq!(prop(&parsed, "done").ty, PropType::Checkbox);
        assert_eq!(
            prop(&parsed, "due").value,
            PropValue::Date("2026-12-23".into())
        );
        assert_eq!(prop(&parsed, "due").ty, PropType::Date);
        assert_eq!(prop(&parsed, "at").ty, PropType::Datetime);
        assert_eq!(prop(&parsed, "empty").value, PropValue::Null);
        assert_eq!(prop(&parsed, "empty").raw, "");
        assert_eq!(prop(&parsed, "nothing").value, PropValue::Null);
        // 引号数字是文本，不是数字。
        assert_eq!(prop(&parsed, "quoted").value, PropValue::Text("123".into()));
        assert_eq!(prop(&parsed, "quoted").ty, PropType::Text);
        assert_eq!(
            prop(&parsed, "single").value,
            PropValue::Text("it's".into())
        );
        assert_eq!(
            prop(&parsed, "link").value,
            PropValue::Link("目标笔记".into())
        );
        assert_eq!(prop(&parsed, "link").ty, PropType::Link);
        assert_eq!(
            prop(&parsed, "bare_link").value,
            PropValue::Link("另一篇|别名".into())
        );
        assert!(parsed.properties.iter().all(|p| p.editable));
    }

    #[test]
    fn comments_and_hash_in_quotes() {
        let content = "---\n# 独立注释\nstatus: 进行中 # 重要\nnote: \"a # b\" # 真注释\nplain: a#b\n\ntitle: x\n---\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert_eq!(parsed.properties.len(), 4);
        assert_eq!(
            prop(&parsed, "status").value,
            PropValue::Text("进行中".into())
        );
        assert_eq!(prop(&parsed, "status").raw, "进行中");
        assert_eq!(prop(&parsed, "note").value, PropValue::Text("a # b".into()));
        assert_eq!(prop(&parsed, "plain").value, PropValue::Text("a#b".into()));
        // set 保留行尾注释，其他行逐字节不变。
        let out = set_property(content, "status", "已完成").unwrap();
        assert_eq!(
            out,
            "---\n# 独立注释\nstatus: 已完成 # 重要\nnote: \"a # b\" # 真注释\nplain: a#b\n\ntitle: x\n---\n"
        );
    }

    #[test]
    fn conservative_roundtrip_complex_yaml() {
        let content = "---\ntitle: 测试 # 标题注释\nnested:\n  sub: 1\n  deep:\n    x: y\nblock: |\n  第一行\n  第二行 # 不是注释\nanchored: &a 值\nalias_ref: *a\ntagged: !!str 123\nflow: {a: 1, b: 2}\nstatus: 进行中\ntitle: 重复标题\n---\n正文 --- 不是 fence\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        for key in ["nested", "block", "anchored", "alias_ref", "tagged", "flow"] {
            assert!(!prop(&parsed, key).editable, "{} 应只读", key);
        }
        // 重复 key：第一项可编辑，后续项只读。
        let titles: Vec<&Property> = parsed
            .properties
            .iter()
            .filter(|p| p.key == "title")
            .collect();
        assert_eq!(titles.len(), 2);
        assert!(titles[0].editable);
        assert!(!titles[1].editable);
        assert_eq!(titles[1].value, PropValue::Text("重复标题".into()));
        // 只读项 raw 保留原文。
        assert!(prop(&parsed, "nested").raw.contains("sub: 1"));
        assert!(prop(&parsed, "block").raw.contains("第二行 # 不是注释"));

        // set 一个简单 key：其余行逐字节不变，注释与顺序保留。
        let out = set_property(content, "status", "已完成").unwrap();
        let expected = content.replace("status: 进行中", "status: 已完成");
        assert_eq!(out, expected);
        // 只读项拒绝 set/remove。
        for key in ["nested", "block", "anchored", "flow"] {
            assert!(set_property(content, key, "x").is_err(), "{}", key);
            assert!(remove_property(content, key).is_err(), "{}", key);
        }
        // 重复 key：set 改第一项，remove 拒绝。
        let out = set_property(content, "title", "新标题").unwrap();
        assert!(out.contains("title: 新标题 # 标题注释"));
        assert!(out.contains("title: 重复标题"));
        assert!(remove_property(content, "title").is_err());
    }

    #[test]
    fn block_list_parse_and_replace() {
        let content = "---\ntags: # 标签注释\n  - 项目\n  - \"a, b\" # item 注释\n  # 独立注释\n  - 'c'\nstatus: ok\n---\n正文\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        let tags = prop(&parsed, "tags");
        assert_eq!(tags.ty, PropType::Tags);
        assert_eq!(
            tags.value,
            PropValue::List(vec!["项目".into(), "a, b".into(), "c".into()])
        );
        assert_eq!(tags.raw, "[项目, \"a, b\", 'c']");
        assert!(tags.editable);

        // 块列表替换为行内列表：key 注释保留在行尾，块内注释保留为独立行。
        let out = set_property(content, "tags", "[新, 标签]").unwrap();
        assert_eq!(
            out,
            "---\ntags: [新, 标签] # 标签注释\n# item 注释\n# 独立注释\nstatus: ok\n---\n正文\n"
        );
        // 删除块列表：独立注释保留，item 注释随删。
        let out = remove_property(content, "tags").unwrap();
        assert_eq!(out, "---\n# 独立注释\nstatus: ok\n---\n正文\n");
    }

    #[test]
    fn block_list_same_indent_and_aliases() {
        let content =
            "---\naliases:\n- 别名一\n- 别名二\nrelated:\n  - \"[[甲]]\"\n  - \"[[乙]]\"\n---\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert_eq!(prop(&parsed, "aliases").ty, PropType::Aliases);
        assert_eq!(
            prop(&parsed, "aliases").value,
            PropValue::List(vec!["别名一".into(), "别名二".into()])
        );
        assert_eq!(prop(&parsed, "related").ty, PropType::List);
        assert_eq!(
            prop(&parsed, "related").value,
            PropValue::List(vec!["[[甲]]".into(), "[[乙]]".into()])
        );
    }

    #[test]
    fn inline_list_quoted_commas() {
        let content = "---\nitems: [a, \"b, c\", 'd, e', 123, true]\nempty_list: []\ntags: [x, y]\nsingle_tag: solo\nalias: 一个别名\n---\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert_eq!(
            prop(&parsed, "items").value,
            PropValue::List(vec![
                "a".into(),
                "b, c".into(),
                "d, e".into(),
                "123".into(),
                "true".into()
            ])
        );
        assert_eq!(prop(&parsed, "items").ty, PropType::List);
        assert_eq!(prop(&parsed, "empty_list").value, PropValue::List(vec![]));
        assert_eq!(prop(&parsed, "tags").ty, PropType::Tags);
        // tags/aliases 标量规范化为单元素列表。
        assert_eq!(prop(&parsed, "single_tag").ty, PropType::Text);
        let content2 = "---\ntags: solo\naliases: 一个别名\n---\n";
        let parsed2 = parse_properties(content2);
        assert_eq!(
            prop(&parsed2, "tags").value,
            PropValue::List(vec!["solo".into()])
        );
        assert_eq!(
            prop(&parsed2, "aliases").value,
            PropValue::List(vec!["一个别名".into()])
        );
    }

    #[test]
    fn infer_type_all() {
        assert_eq!(infer_type("tags", "x"), PropType::Tags);
        assert_eq!(infer_type("tag", "[a]"), PropType::Tags);
        assert_eq!(infer_type("aliases", "x"), PropType::Aliases);
        assert_eq!(infer_type("alias", "x"), PropType::Aliases);
        assert_eq!(infer_type("done", "true"), PropType::Checkbox);
        assert_eq!(infer_type("done", "False"), PropType::Checkbox);
        assert_eq!(infer_type("n", "-12.5"), PropType::Number);
        assert_eq!(infer_type("n", "1e3"), PropType::Number);
        assert_eq!(infer_type("d", "2024-02-29"), PropType::Date);
        assert_eq!(infer_type("d", "2026-02-29"), PropType::Text);
        assert_eq!(infer_type("d", "2026-01-01T09:30"), PropType::Datetime);
        assert_eq!(infer_type("l", "[[目标]]"), PropType::Link);
        assert_eq!(infer_type("l", "\"[[目标]]\""), PropType::Link);
        assert_eq!(infer_type("l", "[a, b]"), PropType::List);
        assert_eq!(infer_type("l", "- a\n- b"), PropType::List);
        assert_eq!(infer_type("t", "你好"), PropType::Text);
        assert_eq!(infer_type("t", "\"123\""), PropType::Text);
        assert_eq!(infer_type("t", ""), PropType::Text);
        assert_eq!(infer_type("t", "yes"), PropType::Text);
    }

    #[test]
    fn prop_type_str_roundtrip() {
        for ty in PropType::all() {
            assert_eq!(PropType::from_str(ty.as_str()), Some(*ty));
            assert!(!ty.label_cn().is_empty());
        }
        assert_eq!(PropType::all().len(), 9);
        assert_eq!(PropType::from_str("nope"), None);
        assert_eq!(PropType::Date.label_cn(), "日期");
        assert_eq!(PropType::Datetime.label_cn(), "日期时间");
    }

    #[test]
    fn format_value_all_types() {
        assert_eq!(format_value(PropType::Text, "你好").unwrap(), "你好");
        assert_eq!(format_value(PropType::Text, "").unwrap(), "");
        // 会被误读为其他类型/结构的文本加引号。
        assert_eq!(format_value(PropType::Text, "true").unwrap(), "\"true\"");
        assert_eq!(format_value(PropType::Text, "123").unwrap(), "\"123\"");
        assert_eq!(
            format_value(PropType::Text, "2026-01-01").unwrap(),
            "\"2026-01-01\""
        );
        assert_eq!(format_value(PropType::Text, "a: b").unwrap(), "\"a: b\"");
        assert_eq!(format_value(PropType::Text, "a # b").unwrap(), "\"a # b\"");
        assert_eq!(format_value(PropType::Text, "[[x]]").unwrap(), "\"[[x]]\"");
        assert_eq!(format_value(PropType::Text, "don't").unwrap(), "don't");

        assert_eq!(format_value(PropType::Number, " -3.50 ").unwrap(), "-3.50");
        assert_eq!(format_value(PropType::Number, "+007").unwrap(), "7");
        assert_eq!(format_value(PropType::Checkbox, "True").unwrap(), "true");
        assert_eq!(format_value(PropType::Checkbox, "false").unwrap(), "false");
        assert_eq!(
            format_value(PropType::Date, "2024-02-29").unwrap(),
            "2024-02-29"
        );
        assert_eq!(
            format_value(PropType::Datetime, "2026-01-01t09:30:00z").unwrap(),
            "2026-01-01T09:30:00Z"
        );
        assert_eq!(
            format_value(PropType::List, "a, b, c").unwrap(),
            "[a, b, c]"
        );
        assert_eq!(format_value(PropType::List, "").unwrap(), "[]");
        assert_eq!(
            format_value(PropType::List, "123, true").unwrap(),
            "[\"123\", \"true\"]"
        );
        assert_eq!(
            format_value(PropType::List, "[[甲]], 乙").unwrap(),
            "[\"[[甲]]\", 乙]"
        );
        assert_eq!(
            format_value(PropType::Tags, "#项目, 工作/重要").unwrap(),
            "[项目, 工作/重要]"
        );
        assert_eq!(
            format_value(PropType::Aliases, "John Doe, 小明").unwrap(),
            "[John Doe, 小明]"
        );
        assert_eq!(
            format_value(PropType::Link, "目标").unwrap(),
            "\"[[目标]]\""
        );
        assert_eq!(
            format_value(PropType::Link, "[[目标]]").unwrap(),
            "\"[[目标]]\""
        );
        assert_eq!(
            format_value(PropType::Link, "\"[[目标]]\"").unwrap(),
            "\"[[目标]]\""
        );
    }

    #[test]
    fn format_value_invalid() {
        assert!(format_value(PropType::Number, "abc").is_err());
        assert!(format_value(PropType::Number, "").is_err());
        assert!(format_value(PropType::Number, "1,000").is_err());
        assert!(format_value(PropType::Number, "inf").is_err());
        assert!(format_value(PropType::Checkbox, "yes").is_err());
        assert!(format_value(PropType::Checkbox, "").is_err());
        assert!(format_value(PropType::Date, "2026-02-29").is_err());
        assert!(format_value(PropType::Date, "2026/01/01").is_err());
        assert!(format_value(PropType::Date, "2026-13-01").is_err());
        assert!(format_value(PropType::Datetime, "2026-01-01").is_err());
        assert!(format_value(PropType::Datetime, "2026-01-01 09:30").is_err());
        assert!(format_value(PropType::Datetime, "2026-01-01T25:30").is_err());
        assert!(format_value(PropType::Link, "").is_err());
        assert!(format_value(PropType::Link, "[[]]").is_err());
        assert!(format_value(PropType::Tags, "有 空格").is_err());
    }

    #[test]
    fn date_validation_leap_year() {
        assert!(is_valid_date("2024-02-29"));
        assert!(!is_valid_date("2026-02-29"));
        assert!(!is_valid_date("1900-02-29"));
        assert!(is_valid_date("2000-02-29"));
        assert!(!is_valid_date("2026-04-31"));
        assert!(!is_valid_date("2026-00-10"));
        assert!(!is_valid_date("2026-1-01"));
        // 非法日期在解析时降级为文本，不报错。
        let parsed = parse_properties("---\nd: 2026-02-29\n---\n");
        assert!(parsed.error.is_none());
        assert_eq!(prop(&parsed, "d").ty, PropType::Text);
    }

    #[test]
    fn bad_yaml_readonly_and_set_rejected() {
        let cases = [
            "---\ntitle: \"未闭合\nstatus: ok\n---\n",
            "---\nitems: [a, b\nstatus: ok\n---\n",
            "---\nitems: [a,, b]\nstatus: ok\n---\n",
            "---\ntitle: x\n\tstatus: ok\n---\n",
            "---\n  缩进孤儿行\nstatus: ok\n---\n",
        ];
        for content in cases {
            let parsed = parse_properties(content);
            assert!(parsed.has_frontmatter, "{:?}", content);
            assert!(parsed.error.is_some(), "{:?} 应报错", content);
            assert!(
                parsed.properties.iter().all(|p| !p.editable),
                "{:?} 应全部只读",
                content
            );
            assert!(set_property(content, "status", "done").is_err());
            assert!(remove_property(content, "status").is_err());
            assert!(property_map(content).is_empty());
        }
    }

    #[test]
    fn create_frontmatter_when_missing() {
        let out = set_property("# 标题\n正文\n", "status", "进行中").unwrap();
        assert_eq!(out, "---\nstatus: 进行中\n---\n# 标题\n正文\n");
        let out = set_property("", "title", "空文件").unwrap();
        assert_eq!(out, "---\ntitle: 空文件\n---\n");
        // 无 closing fence 视为无 frontmatter，在文件头创建。
        let out = set_property("---\n正文\n", "a", "1").unwrap();
        assert_eq!(out, "---\na: 1\n---\n---\n正文\n");
    }

    #[test]
    fn insert_into_existing_frontmatter() {
        let content = "---\ntitle: x\n---  \n正文\n";
        let out = set_property(content, "status", "ok").unwrap();
        assert_eq!(out, "---\ntitle: x\nstatus: ok\n---  \n正文\n");
        // 空 frontmatter。
        let out = set_property("---\n---\n正文\n", "a", "1").unwrap();
        assert_eq!(out, "---\na: 1\n---\n正文\n");
        // 插入空值。
        let out = set_property(content, "empty", "").unwrap();
        assert!(out.contains("empty:\n"));
    }

    #[test]
    fn remove_property_cases() {
        let content = "---\ntitle: x # 注释\nstatus: ok\n---\n正文\n";
        let out = remove_property(content, "title").unwrap();
        assert_eq!(out, "---\nstatus: ok\n---\n正文\n");
        // 删光后保留 fence。
        let out = remove_property(&out, "status").unwrap();
        assert_eq!(out, "---\n---\n正文\n");
        assert!(remove_property(content, "不存在").is_err());
        assert!(remove_property("正文\n", "title").is_err());
    }

    #[test]
    fn set_validation() {
        let content = "---\ntitle: x\n---\n";
        assert!(set_property(content, "", "v").is_err());
        assert!(set_property(content, "a:b", "v").is_err());
        assert!(set_property(content, "a\nb", "v").is_err());
        assert!(set_property(content, " title", "v").is_err());
        assert!(set_property(content, "ok", "a\nb").is_err());
        assert!(set_property(content, "ok", "[a, b").is_err());
        assert!(set_property(content, "ok", "{a: 1}").is_err());
        assert!(set_property(content, "ok", "值 # 注释").is_err());
        // 中文 key 与带空格 key 合法。
        assert!(set_property(content, "状态", "进行中").is_ok());
        assert!(set_property(content, "my key", "v").is_ok());
    }

    #[test]
    fn crlf_preserved() {
        let content = "---\r\ntitle: x # 注释\r\nstatus: 进行中\r\n---\r\n正文\r\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert_eq!(
            prop(&parsed, "status").value,
            PropValue::Text("进行中".into())
        );
        // 就地替换保留 CRLF。
        let out = set_property(content, "status", "已完成").unwrap();
        assert_eq!(
            out,
            "---\r\ntitle: x # 注释\r\nstatus: 已完成\r\n---\r\n正文\r\n"
        );
        // 插入新行用 CRLF。
        let out = set_property(content, "priority", "1").unwrap();
        assert_eq!(
            out,
            "---\r\ntitle: x # 注释\r\nstatus: 进行中\r\npriority: 1\r\n---\r\n正文\r\n"
        );
        // 无 frontmatter 的 CRLF 文件创建时用 CRLF。
        let out = set_property("正文\r\n第二行\r\n", "a", "1").unwrap();
        assert_eq!(out, "---\r\na: 1\r\n---\r\n正文\r\n第二行\r\n");
        // 删除保留其余 CRLF。
        let out = remove_property(content, "title").unwrap();
        assert_eq!(out, "---\r\nstatus: 进行中\r\n---\r\n正文\r\n");
    }

    #[test]
    fn property_map_only_parseable() {
        let content =
            "---\ntitle: x\ncount: 3\nnested:\n  a: 1\ntags: [甲, 乙]\ntitle: 重复\n---\n";
        let map = property_map(content);
        assert_eq!(map.get("title"), Some(&PropValue::Text("x".into())));
        assert_eq!(map.get("count"), Some(&PropValue::Number(3.0)));
        assert_eq!(
            map.get("tags"),
            Some(&PropValue::List(vec!["甲".into(), "乙".into()]))
        );
        assert!(!map.contains_key("nested"));
        assert_eq!(map.len(), 3);
        assert!(property_map("正文\n").is_empty());
    }

    #[test]
    fn prop_value_display_and_as_list() {
        assert_eq!(PropValue::Null.display(), "");
        assert_eq!(PropValue::Bool(true).display(), "true");
        assert_eq!(PropValue::Bool(false).display(), "false");
        assert_eq!(
            PropValue::List(vec!["a".into(), "b".into()]).display(),
            "a, b"
        );
        assert_eq!(PropValue::Number(3.0).display(), "3");
        assert_eq!(PropValue::Number(3.5).display(), "3.5");
        assert_eq!(PropValue::Link("目标".into()).display(), "目标");
        assert_eq!(PropValue::Null.as_list(), Vec::<String>::new());
        assert_eq!(PropValue::Text("x".into()).as_list(), vec!["x".to_string()]);
        assert_eq!(
            PropValue::List(vec!["a".into()]).as_list(),
            vec!["a".to_string()]
        );
        assert_eq!(
            PropValue::Link("目标".into()).as_list(),
            vec!["[[目标]]".to_string()]
        );
    }

    #[test]
    fn quoted_key_and_complex_key() {
        let content = "---\n\"my key\": 值\n[流式, 键]: 只读\n---\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert!(prop(&parsed, "my key").editable);
        let out = set_property(content, "my key", "新值").unwrap();
        assert!(out.contains("\"my key\": 新值"));
        assert!(!prop(&parsed, "[流式, 键]").editable);
    }

    #[test]
    fn multiline_flow_and_continuation_readonly() {
        let content = "---\nitems: [a,\n  b]\ndesc: 第一行\n  续行\nstatus: ok\n---\n";
        let parsed = parse_properties(content);
        assert!(parsed.error.is_none(), "{:?}", parsed.error);
        assert!(!prop(&parsed, "items").editable);
        assert!(!prop(&parsed, "desc").editable);
        assert!(prop(&parsed, "status").editable);
        let out = set_property(content, "status", "done").unwrap();
        assert_eq!(out, content.replace("status: ok", "status: done"));
    }

    #[test]
    fn format_then_set_roundtrip() {
        let content = "---\ntitle: x\n---\n正文\n";
        let yaml = format_value(PropType::Tags, "#甲, 乙").unwrap();
        let out = set_property(content, "tags", &yaml).unwrap();
        let parsed = parse_properties(&out);
        assert_eq!(
            prop(&parsed, "tags").value,
            PropValue::List(vec!["甲".into(), "乙".into()])
        );
        let yaml = format_value(PropType::Link, "目标笔记").unwrap();
        let out = set_property(&out, "related", &yaml).unwrap();
        let parsed = parse_properties(&out);
        assert_eq!(
            prop(&parsed, "related").value,
            PropValue::Link("目标笔记".into())
        );
        // 文本 "true" 往返仍是文本。
        let yaml = format_value(PropType::Text, "true").unwrap();
        let out = set_property(&out, "flag_text", &yaml).unwrap();
        let parsed = parse_properties(&out);
        assert_eq!(
            prop(&parsed, "flag_text").value,
            PropValue::Text("true".into())
        );
    }
}
