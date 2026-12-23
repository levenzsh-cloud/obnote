//! P2 数据层：CSV 导入（纯逻辑，纯 std）。
//!
//! RFC 4180 子集解析 + 列角色映射 + 导入计划生成（标题清洗、重名后缀、
//! frontmatter YAML 生成）。只产出计划，不落盘。

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq)]
pub struct CsvTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// 解析 CSV 文本。
///
/// 支持引号字段、`""` 转义、字段内逗号/换行、CRLF/LF/CR、BOM 去除；
/// 空行跳过。首行为表头：表头去首尾空白，空表头或重复表头补 `列N`
/// （N 为列序号，从 1 起；补名仍冲突时再加 `-2`/`-3` 后缀）。
/// 数据行列数不足补空、多余截断。空文件（无表头行）返回中文错误。
pub fn parse_csv(text: &str) -> Result<CsvTable, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let records = parse_records(text)?;
    let mut iter = records.into_iter();
    let raw_headers = match iter.next() {
        Some(headers) => headers,
        None => return Err("CSV 文件为空，没有表头行".to_string()),
    };
    let headers = normalize_headers(&raw_headers);
    let width = headers.len();
    let rows = iter
        .map(|mut row| {
            row.resize(width, String::new());
            row.truncate(width);
            row
        })
        .collect();
    Ok(CsvTable { headers, rows })
}

/// 状态机切分记录；跳过空行（整行无内容或仅空白，且无逗号/引号）。
fn parse_records(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    // 当前记录是否出现过任何实质内容（字符、逗号或引号）。
    let mut record_has_content = false;
    let mut field_started = false;

    // 收尾一条记录：空行（无实质内容）直接丢弃。
    fn finish_record(
        records: &mut Vec<Vec<String>>,
        record: &mut Vec<String>,
        field: &mut String,
        has_content: bool,
    ) {
        record.push(std::mem::take(field));
        if has_content {
            records.push(std::mem::take(record));
        } else {
            record.clear();
        }
    }

    while let Some(c) = chars.next() {
        if !field_started && field.is_empty() && c == '"' {
            // 引号字段：仅当引号是字段首字符时生效。
            record_has_content = true;
            field_started = true;
            let mut closed = false;
            while let Some(q) = chars.next() {
                if q == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    field.push(q);
                }
            }
            if !closed {
                return Err("CSV 解析失败：引号字段未闭合".to_string());
            }
            // 闭合引号之后到分隔符之间的字符宽容地并入字段。
            continue;
        }
        match c {
            ',' => {
                record_has_content = true;
                record.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                finish_record(
                    &mut records,
                    &mut record,
                    &mut field,
                    record_has_content,
                );
                record_has_content = false;
                field_started = false;
            }
            _ => {
                if !c.is_whitespace() {
                    record_has_content = true;
                }
                field_started = true;
                field.push(c);
            }
        }
    }
    // 文件末尾无换行时的最后一行。
    if record_has_content || !record.is_empty() || !field.is_empty() {
        finish_record(&mut records, &mut record, &mut field, record_has_content);
    }
    Ok(records)
}

fn normalize_headers(raw: &[String]) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut headers = Vec::with_capacity(raw.len());
    for (index, name) in raw.iter().enumerate() {
        let name = name.trim();
        let mut candidate = if name.is_empty() || seen.contains(name) {
            format!("列{}", index + 1)
        } else {
            name.to_string()
        };
        if seen.contains(&candidate) {
            let base = candidate.clone();
            let mut suffix = 2;
            while seen.contains(&candidate) {
                candidate = format!("{}-{}", base, suffix);
                suffix += 1;
            }
        }
        seen.insert(candidate.clone());
        headers.push(candidate);
    }
    headers
}

#[derive(Debug, Clone, PartialEq)]
pub enum ColumnRole {
    Title,
    Property(String),
    Body,
    Ignore,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportPlan {
    /// 目标文件夹 rel，可空（vault 根目录）。
    pub folder: String,
    /// 与 headers 等长；长度不足时缺失列按 Property(列名) 处理。
    pub roles: Vec<ColumnRole>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedNote {
    pub rel_path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportReport {
    pub created: Vec<String>,
    /// (数据行号，从 1 起, 跳过原因)
    pub skipped: Vec<(usize, String)>,
}

/// 默认映射猜测：列名含 标题/title/name/名称 → Title（仅首个），
/// 含 正文/body/content/备注 → Body，其余 Property(列名)。
pub fn guess_roles(headers: &[String]) -> Vec<ColumnRole> {
    let mut title_taken = false;
    headers
        .iter()
        .map(|header| {
            let lower = header.to_ascii_lowercase();
            let is_title = header.contains("标题")
                || header.contains("名称")
                || lower.contains("title")
                || lower.contains("name");
            let is_body = header.contains("正文")
                || header.contains("备注")
                || lower.contains("body")
                || lower.contains("content");
            if is_title && !title_taken {
                title_taken = true;
                ColumnRole::Title
            } else if is_body {
                ColumnRole::Body
            } else {
                ColumnRole::Property(header.clone())
            }
        })
        .collect()
}

/// 生成导入计划：每行一篇笔记。
///
/// - 标题列取首个 Title 角色，无则第一列；标题清洗为合法文件名
///   （去掉 `/\:*?"<>|` 与控制字符、首尾空格与点、尾部 `.md`），
///   清洗后为空则跳过并记入 skipped。
/// - 与 `existing` 或计划内已生成路径重名时加 ` 2`/` 3` 后缀。
/// - content = frontmatter（Property 列；空值不写；数字/布尔/日期裸写，
///   其余必要时双引号转义）+ 正文（Body 列拼为段落；
///   无 Body 内容时正文为 `# 标题`）。
/// - 多余的 Title 角色列按 Property(列名) 处理，避免数据丢失。
pub fn plan_import(
    table: &CsvTable,
    plan: &ImportPlan,
    existing: &BTreeSet<String>,
) -> (Vec<PlannedNote>, ImportReport) {
    let mut notes = Vec::new();
    let mut report = ImportReport {
        created: Vec::new(),
        skipped: Vec::new(),
    };
    if table.headers.is_empty() {
        return (notes, report);
    }
    let role_of = |index: usize| -> ColumnRole {
        plan.roles
            .get(index)
            .cloned()
            .unwrap_or_else(|| ColumnRole::Property(table.headers[index].clone()))
    };
    let title_col = (0..table.headers.len())
        .find(|&i| role_of(i) == ColumnRole::Title)
        .unwrap_or(0);
    let folder = plan
        .folder
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let folder = if folder == "." { String::new() } else { folder };

    let mut used: BTreeSet<String> = existing.clone();
    for (row_index, row) in table.rows.iter().enumerate() {
        let cell = |index: usize| -> &str { row.get(index).map(|s| s.as_str()).unwrap_or("") };
        let title = clean_title(cell(title_col));
        if title.is_empty() {
            report
                .skipped
                .push((row_index + 1, "标题为空".to_string()));
            continue;
        }
        let rel_path = unique_rel_path(&folder, &title, &mut used);

        let mut properties: Vec<(String, String)> = Vec::new();
        let mut body_parts: Vec<String> = Vec::new();
        for index in 0..table.headers.len() {
            if index == title_col {
                continue;
            }
            let value = cell(index);
            match role_of(index) {
                ColumnRole::Title => {
                    push_property(&mut properties, &table.headers[index], value)
                }
                ColumnRole::Property(name) => {
                    let key = if name.trim().is_empty() {
                        table.headers[index].clone()
                    } else {
                        name
                    };
                    push_property(&mut properties, &key, value);
                }
                ColumnRole::Body => {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        body_parts.push(trimmed.to_string());
                    }
                }
                ColumnRole::Ignore => {}
            }
        }

        let body = if body_parts.is_empty() {
            format!("# {}\n", title)
        } else {
            format!("{}\n", body_parts.join("\n\n"))
        };
        let content = if properties.is_empty() {
            body
        } else {
            let mut text = String::from("---\n");
            for (key, value) in &properties {
                text.push_str(&format!(
                    "{}: {}\n",
                    yaml_key(key),
                    yaml_scalar(value)
                ));
            }
            text.push_str("---\n\n");
            text.push_str(&body);
            text
        };
        report.created.push(rel_path.clone());
        notes.push(PlannedNote { rel_path, content });
    }
    (notes, report)
}

fn push_property(properties: &mut Vec<(String, String)>, key: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    // 同名属性只保留先出现的一个，保证 frontmatter 无重复键。
    if properties.iter().any(|(existing, _)| existing == key) {
        return;
    }
    properties.push((key.to_string(), value.to_string()));
}

fn unique_rel_path(folder: &str, title: &str, used: &mut BTreeSet<String>) -> String {
    let make = |stem: &str| {
        if folder.is_empty() {
            format!("{}.md", stem)
        } else {
            format!("{}/{}.md", folder, stem)
        }
    };
    let mut candidate = make(title);
    let mut suffix = 2;
    while used.contains(&candidate) {
        candidate = make(&format!("{} {}", title, suffix));
        suffix += 1;
    }
    used.insert(candidate.clone());
    candidate
}

/// 标题清洗为合法文件名（不含扩展名）。
fn clean_title(raw: &str) -> String {
    let mut title: String = raw
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .filter(|c| !c.is_control())
        .collect();
    title = title.trim().trim_matches('.').trim().to_string();
    if title.len() > 3
        && title
            .get(title.len() - 3..)
            .map_or(false, |tail| tail.eq_ignore_ascii_case(".md"))
    {
        title.truncate(title.len() - 3);
        title = title.trim().trim_matches('.').trim().to_string();
    }
    title
}

// ---------------------------------------------------------------------------
// YAML 标量
// ---------------------------------------------------------------------------

fn yaml_key(key: &str) -> String {
    let key = key.trim();
    if key.is_empty()
        || key.contains([':', '#', '[', ']', '{', '}', ',', '"', '\''])
        || key.starts_with(['-', '?', '!', '&', '*', '|', '>', '%', '@', '`'])
    {
        yaml_quote(key)
    } else {
        key.to_string()
    }
}

/// 属性值 YAML 写法：数字/布尔/日期裸写，其余必要时双引号转义。
fn yaml_scalar(value: &str) -> String {
    if is_number(value) || is_bool(value) || is_date_or_datetime(value) {
        return value.to_string();
    }
    if needs_quote(value) {
        yaml_quote(value)
    } else {
        value.to_string()
    }
}

fn is_number(value: &str) -> bool {
    // 整数/小数/科学计数法；不接受 inf/nan/十六进制等 YAML 特殊形式。
    let body = value
        .strip_prefix('-')
        .or_else(|| value.strip_prefix('+'))
        .unwrap_or(value);
    if body.is_empty() {
        return false;
    }
    let (mantissa, exponent) = match body.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (body, None),
    };
    let mantissa_ok = {
        let mut parts = mantissa.splitn(2, '.');
        let int_part = parts.next().unwrap_or("");
        let frac_part = parts.next();
        !int_part.is_empty()
            && int_part.chars().all(|c| c.is_ascii_digit())
            && frac_part.map_or(true, |frac| {
                !frac.is_empty() && frac.chars().all(|c| c.is_ascii_digit())
            })
    };
    let exponent_ok = exponent.map_or(true, |exp| {
        let digits = exp
            .strip_prefix('-')
            .or_else(|| exp.strip_prefix('+'))
            .unwrap_or(exp);
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
    });
    mantissa_ok && exponent_ok
}

fn is_bool(value: &str) -> bool {
    value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false")
}

/// `YYYY-MM-DD` 或带时间的 `YYYY-MM-DD[ T]HH:MM[:SS]`。
fn is_date_or_datetime(value: &str) -> bool {
    let bytes = value.as_bytes();
    let digit = |i: usize| bytes.get(i).map_or(false, |b| b.is_ascii_digit());
    let date_ok = bytes.len() >= 10
        && (0..4).all(digit)
        && bytes[4] == b'-'
        && digit(5)
        && digit(6)
        && bytes[7] == b'-'
        && digit(8)
        && digit(9);
    if !date_ok {
        return false;
    }
    if bytes.len() == 10 {
        return true;
    }
    // 时间部分：分隔符 + HH:MM，可选 :SS 与时区后缀。
    let rest = &value[10..];
    let time = match rest.strip_prefix(' ').or_else(|| rest.strip_prefix('T')) {
        Some(time) => time,
        None => return false,
    };
    let tb = time.as_bytes();
    tb.len() >= 5
        && tb[0].is_ascii_digit()
        && tb[1].is_ascii_digit()
        && tb[2] == b':'
        && tb[3].is_ascii_digit()
        && tb[4].is_ascii_digit()
}

fn needs_quote(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    // 会被 YAML 解析成非文本的类型词，加引号保文本。
    if matches!(
        value.to_ascii_lowercase().as_str(),
        "null" | "~" | "yes" | "no" | "on" | "off" | ".inf" | "-.inf" | ".nan"
    ) {
        return true;
    }
    if value.contains(':') || value.starts_with('#') || value.contains(" #") {
        return true;
    }
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, '[' | ']' | '{' | '}' | '"' | '\\'))
    {
        return true;
    }
    if value.starts_with([
        '!', '&', '*', '|', '>', '%', '@', '`', '\'', ',', '?',
    ]) {
        return true;
    }
    // "- "、"? "、": " 与单独的 "-"/"?"/":" 是 YAML 结构指示符。
    if matches!(value, "-" | "?" | ":")
        || value.starts_with("- ")
        || value.starts_with("? ")
        || value.starts_with(": ")
    {
        return true;
    }
    value != value.trim()
}

fn yaml_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_quotes_escapes_and_embedded_newline() {
        let table = parse_csv(
            "标题,备注\n\"含,逗号\",\"他说\"\"你好\"\"\"\n\"多行\",\"第一行\n第二行\"\n",
        )
        .unwrap();
        assert_eq!(table.headers, vec!["标题", "备注"]);
        assert_eq!(table.rows[0], vec!["含,逗号", "他说\"你好\""]);
        assert_eq!(table.rows[1], vec!["多行", "第一行\n第二行"]);
    }

    #[test]
    fn parse_bom_crlf_and_blank_lines() {
        let table =
            parse_csv("\u{feff}标题,值\r\n甲,1\r\n\r\n乙,2\r\n").unwrap();
        assert_eq!(table.headers, vec!["标题", "值"]);
        assert_eq!(table.rows, vec![vec!["甲", "1"], vec!["乙", "2"]]);
    }

    #[test]
    fn parse_header_fill_and_row_width() {
        let table = parse_csv("标题,,标题\n甲,1\n乙,2,3,多余\n").unwrap();
        assert_eq!(table.headers, vec!["标题", "列2", "列3"]);
        // 列数不足补空、多余截断
        assert_eq!(table.rows[0], vec!["甲", "1", ""]);
        assert_eq!(table.rows[1], vec!["乙", "2", "3"]);
    }

    #[test]
    fn parse_empty_is_error() {
        assert!(parse_csv("").is_err());
        assert!(parse_csv("\n\n").is_err());
        assert!(parse_csv("标题\n").unwrap().rows.is_empty());
        assert!(parse_csv("标题\n\"未闭合").is_err());
    }

    #[test]
    fn guess_roles_rules() {
        let headers: Vec<String> = ["名称", "作者", "正文", "title", "备注", "content"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            guess_roles(&headers),
            vec![
                ColumnRole::Title,
                ColumnRole::Property("作者".to_string()),
                ColumnRole::Body,
                // 第二个标题类列不再是 Title
                ColumnRole::Property("title".to_string()),
                ColumnRole::Body,
                ColumnRole::Body,
            ]
        );
    }

    #[test]
    fn plan_dedupe_skip_and_yaml() {
        let table = parse_csv(
            "标题,数量,已完成,日期,说明,正文\n\
             我的/笔记,42,true,2026-12-23,时间: 上午,正文内容\n\
             我的笔记,3.5,false,2026-01-01,#标签,\n\
             ,1,true,2026-01-02,无标题行,正文\n\
             纯标题,,, ,,\n",
        )
        .unwrap();
        let plan = ImportPlan {
            folder: "导入".to_string(),
            roles: guess_roles(&table.headers),
        };
        let existing: BTreeSet<String> = ["导入/我的笔记.md".to_string()].into_iter().collect();
        let (notes, report) = plan_import(&table, &plan, &existing);
        assert_eq!(
            report.created,
            vec![
                "导入/我的笔记 2.md",
                "导入/我的笔记 3.md",
                "导入/纯标题.md"
            ]
        );
        assert_eq!(report.skipped, vec![(3, "标题为空".to_string())]);
        // 数字/布尔/日期裸写，含冒号与 # 开头加引号
        assert_eq!(
            notes[0].content,
            "---\n数量: 42\n已完成: true\n日期: 2026-12-23\n说明: \"时间: 上午\"\n---\n\n正文内容\n"
        );
        // 正文列为空时回退为标题
        assert_eq!(
            notes[1].content,
            "---\n数量: 3.5\n已完成: false\n日期: 2026-01-01\n说明: \"#标签\"\n---\n\n# 我的笔记\n"
        );
        // 属性全空时不写 frontmatter
        assert_eq!(notes[2].content, "# 纯标题\n");
        assert_eq!(notes.len(), 3);
    }

    #[test]
    fn plan_title_cleaning_and_no_title_role() {
        let table = CsvTable {
            headers: vec!["列1".to_string(), "列2".to_string()],
            rows: vec![
                vec!["  .报告:2026?.md  ".to_string(), "值".to_string()],
                vec!["///".to_string(), "值".to_string()],
            ],
        };
        let plan = ImportPlan {
            folder: String::new(),
            roles: vec![ColumnRole::Ignore, ColumnRole::Ignore],
        };
        // 无 Title 角色时标题列取第一列（即使标了 Ignore）
        let (notes, report) = plan_import(&table, &plan, &BTreeSet::new());
        assert_eq!(report.created, vec!["报告2026.md"]);
        assert_eq!(notes[0].content, "# 报告2026\n");
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].0, 2);
    }

    #[test]
    fn plan_body_join_and_ignore() {
        let table = CsvTable {
            headers: vec!["标题".into(), "正文".into(), "备注".into(), "丢弃".into()],
            rows: vec![vec!["甲".into(), "第一段".into(), "第二段".into(), "x".into()]],
        };
        let plan = ImportPlan {
            folder: "文件夹/".into(),
            roles: vec![
                ColumnRole::Title,
                ColumnRole::Body,
                ColumnRole::Body,
                ColumnRole::Ignore,
            ],
        };
        let (notes, _) = plan_import(&table, &plan, &BTreeSet::new());
        assert_eq!(notes[0].rel_path, "文件夹/甲.md");
        assert_eq!(notes[0].content, "第一段\n\n第二段\n");
    }

    #[test]
    fn yaml_scalar_rules() {
        assert_eq!(yaml_scalar("42"), "42");
        assert_eq!(yaml_scalar("-3.14"), "-3.14");
        assert_eq!(yaml_scalar("1e5"), "1e5");
        assert_eq!(yaml_scalar("true"), "true");
        assert_eq!(yaml_scalar("2026-12-23"), "2026-12-23");
        assert_eq!(yaml_scalar("2026-12-23 18:30"), "2026-12-23 18:30");
        assert_eq!(yaml_scalar("普通文本"), "普通文本");
        assert_eq!(yaml_scalar("含:冒号"), "\"含:冒号\"");
        assert_eq!(yaml_scalar("#开头"), "\"#开头\"");
        assert_eq!(yaml_scalar("yes"), "\"yes\"");
        assert_eq!(yaml_scalar("null"), "\"null\"");
        assert_eq!(yaml_scalar("带\"引号"), "\"带\\\"引号\"");
        assert_eq!(yaml_scalar("1.2.3"), "1.2.3");
    }
}
