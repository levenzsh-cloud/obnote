//! Markdown metadata extraction helpers (frontmatter, headings, tags,
//! word count) shared by the resident index. Vault walking/indexing
//! lives in `crate::index`; everything here is pure and unit-tested.

#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    pub name: String,
    /// Path relative to the vault root, using `/` separators.
    pub rel_path: String,
    pub is_dir: bool,
    pub children: Vec<TreeNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
    /// Byte offset of the heading line in the full content
    /// (frontmatter included) — outline click jumps here.
    pub offset: usize,
    /// 0-based line number in the full content.
    pub line: usize,
}

/// Split off YAML frontmatter (`---` fences at the top). Returns
/// (properties, remaining body).
pub fn split_frontmatter(content: &str) -> (Vec<(String, String)>, &str) {
    let Some(rest) = content.strip_prefix("---\n") else {
        return (Vec::new(), content);
    };
    let Some(end) = rest.find("\n---") else {
        return (Vec::new(), content);
    };
    let mut props = Vec::new();
    for line in rest[..end].lines() {
        if let Some((k, v)) = line.split_once(':') {
            props.push((
                k.trim().to_string(),
                v.trim().trim_matches(|c| c == '[' || c == ']').to_string(),
            ));
        }
    }
    let body = &rest[end + 4..];
    (props, body.strip_prefix('\n').unwrap_or(body))
}

pub fn extract_headings(content: &str) -> Vec<Heading> {
    let (_, body) = split_frontmatter(content);
    let body_offset = content.len() - body.len();
    let first_line = content[..body_offset].matches('\n').count();
    let mut in_code = false;
    let mut out = Vec::new();
    let mut pos = 0usize;
    for (i, line) in body.lines().enumerate() {
        let line_offset = body_offset + pos;
        pos += line.len() + 1;
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let trimmed = line.trim_start();
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            out.push(Heading {
                level,
                text: trimmed[level..].trim().to_string(),
                offset: line_offset,
                line: first_line + i,
            });
        }
    }
    out
}

/// `#tag` occurrences (frontmatter `tags:` list included), without the `#`.
pub fn extract_tags(content: &str) -> Vec<String> {
    let (props, body) = split_frontmatter(content);
    let mut out = Vec::new();
    for (k, v) in &props {
        if k == "tags" {
            for t in v.trim_matches(|c| c == '[' || c == ']').split(',') {
                let t = t.trim().trim_start_matches('#');
                if !t.is_empty() {
                    out.push(t.to_string());
                }
            }
        }
    }
    let mut in_code = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code
            || line.trim_start().starts_with('#') && line.contains(' ') && !line.contains(" #")
        {
            // heading lines are not tags; still scan for inline tags below
            if in_code {
                continue;
            }
        }
        for word in line.split_whitespace() {
            if let Some(tag) = word.strip_prefix('#') {
                let tag: String = tag
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == '/')
                    .collect();
                if !tag.is_empty() && !tag.chars().next().unwrap().is_ascii_digit() {
                    out.push(tag);
                }
            }
        }
    }
    out
}

/// Word count the way Obsidian roughly reports it: CJK characters count one
/// each, other whitespace-separated tokens count one each.
pub fn word_count(content: &str) -> usize {
    let (_, body) = split_frontmatter(content);
    let mut count = 0;
    for token in body.split_whitespace() {
        let cjk = token
            .chars()
            .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
            .count();
        if cjk > 0 {
            count += cjk;
            let rest: String = token
                .chars()
                .filter(|c| !('\u{4e00}'..='\u{9fff}').contains(c))
                .collect();
            if rest.chars().any(|c| c.is_alphanumeric()) {
                count += 1;
            }
        } else if token.chars().any(|c| c.is_alphanumeric()) {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_links_tags() {
        let md = "---\ntags: [入门, obnote]\n---\n\n# 标题\n\n正文 [[双链与图谱|别名]] 与 [[项目/GPUI 复刻计划#切片]]，标签 #工作流。\n\n## 小节\n\n```\n# 不是标题\n```\n";
        let headings = extract_headings(md);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].text, "标题");
        assert_eq!(&md[headings[0].offset..headings[0].offset + 2], "# ");
        assert_eq!(headings[0].line, 4);
        assert_eq!(headings[1].text, "小节");
        assert!(headings[1].offset > headings[0].offset);
        let tags = extract_tags(md);
        assert!(tags.contains(&"入门".to_string()));
        assert!(tags.contains(&"工作流".to_string()));
        assert!(word_count(md) > 10);
    }
}
