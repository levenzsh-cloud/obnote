//! Vault scanning and metadata extraction.
//!
//! A vault is just a folder of Markdown files. This module walks the folder,
//! builds the file tree shown in the left sidedock, and extracts the metadata
//! (headings, wikilinks, tags, frontmatter) that powers the outline,
//! backlinks and tag panels. Everything here is pure and unit-tested; the UI
//! layer only renders what these functions return.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct TreeNode {
    pub name: String,
    /// Path relative to the vault root, using `/` separators.
    pub rel_path: String,
    pub is_dir: bool,
    pub children: Vec<TreeNode>,
}

#[derive(Debug, Clone)]
pub struct Note {
    pub rel_path: String,
    /// File name without the `.md` extension; wikilinks resolve against this.
    pub title: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Vault {
    pub root: PathBuf,
    pub name: String,
    pub tree: Vec<TreeNode>,
    /// rel_path -> note
    pub notes: BTreeMap<String, Note>,
}

impl Vault {
    pub fn load(root: &Path) -> Vault {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Vault".to_string());
        let mut notes = BTreeMap::new();
        let tree = scan_dir(root, root, &mut notes);
        Vault {
            root: root.to_path_buf(),
            name,
            tree,
            notes,
        }
    }

    /// Resolve a wikilink target (`[[双链与图谱]]` or `[[知识库/双链与图谱]]`)
    /// to a note rel_path.
    pub fn resolve_link(&self, target: &str) -> Option<String> {
        let target = target.trim().trim_end_matches(".md");
        let with_ext = format!("{target}.md");
        if self.notes.contains_key(&with_ext) {
            return Some(with_ext);
        }
        self.notes
            .values()
            .find(|n| n.title == target)
            .map(|n| n.rel_path.clone())
    }

    /// Notes that link to `rel_path`, as (rel_path, title) pairs.
    pub fn backlinks(&self, rel_path: &str) -> Vec<(String, String)> {
        let Some(note) = self.notes.get(rel_path) else {
            return Vec::new();
        };
        let title = note.title.clone();
        self.notes
            .values()
            .filter(|n| n.rel_path != rel_path)
            .filter(|n| {
                extract_links(&n.content)
                    .iter()
                    .any(|l| l == &title || format!("{l}.md") == rel_path)
            })
            .map(|n| (n.rel_path.clone(), n.title.clone()))
            .collect()
    }

    /// Tag -> count across the whole vault, most used first.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for note in self.notes.values() {
            for tag in extract_tags(&note.content) {
                *counts.entry(tag).or_default() += 1;
            }
        }
        let mut v: Vec<_> = counts.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }
}

fn scan_dir(root: &Path, dir: &Path, notes: &mut BTreeMap<String, Note>) -> Vec<TreeNode> {
    let mut entries: Vec<_> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).collect(),
        Err(_) => return Vec::new(),
    };
    entries.sort_by_key(|e| e.file_name());
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue; // skip .obsidian, .git, etc.
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            let children = scan_dir(root, &path, notes);
            dirs.push(TreeNode {
                name,
                rel_path: rel,
                is_dir: true,
                children,
            });
        } else if name.ends_with(".md") {
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let title = name.trim_end_matches(".md").to_string();
            notes.insert(
                rel.clone(),
                Note {
                    rel_path: rel.clone(),
                    title,
                    content,
                },
            );
            files.push(TreeNode {
                name,
                rel_path: rel,
                is_dir: false,
                children: Vec::new(),
            });
        }
    }
    dirs.extend(files);
    dirs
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
            props.push((k.trim().to_string(), v.trim().trim_matches(|c| c == '[' || c == ']').to_string()));
        }
    }
    let body = &rest[end + 4..];
    (props, body.strip_prefix('\n').unwrap_or(body))
}

pub fn extract_headings(content: &str) -> Vec<Heading> {
    let (_, body) = split_frontmatter(content);
    let mut in_code = false;
    let mut out = Vec::new();
    for line in body.lines() {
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
            });
        }
    }
    out
}

/// Wikilink targets in order of appearance, alias/heading stripped.
pub fn extract_links(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else { break };
        let inner = &after[..end];
        let target = inner
            .split('|')
            .next()
            .unwrap_or(inner)
            .split('#')
            .next()
            .unwrap_or(inner)
            .trim();
        if !target.is_empty() {
            out.push(target.to_string());
        }
        rest = &after[end + 2..];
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
        if in_code || line.trim_start().starts_with('#') && line.contains(' ') && !line.contains(" #") {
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
    fn scans_sample_vault_tree_and_notes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = Vault::load(&root);
        assert_eq!(vault.name, "sample-vault");
        assert_eq!(vault.notes.len(), 8);
        // folders sort before files
        assert!(vault.tree[0].is_dir);
        assert!(vault.notes.contains_key("欢迎使用 obnote.md"));
        assert!(vault.notes.contains_key("项目/GPUI 复刻计划.md"));
        assert_eq!(
            vault.resolve_link("双链与图谱").as_deref(),
            Some("知识库/双链与图谱.md")
        );
        let backlinks = vault.backlinks("欢迎使用 obnote.md");
        assert!(backlinks.len() >= 4, "backlinks: {backlinks:?}");
    }

    #[test]
    fn parses_headings_links_tags() {
        let md = "---\ntags: [入门, obnote]\n---\n\n# 标题\n\n正文 [[双链与图谱|别名]] 与 [[项目/GPUI 复刻计划#切片]]，标签 #工作流。\n\n## 小节\n\n```\n# 不是标题\n```\n";
        let headings = extract_headings(md);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].text, "标题");
        assert_eq!(
            extract_links(md),
            vec!["双链与图谱".to_string(), "项目/GPUI 复刻计划".to_string()]
        );
        let tags = extract_tags(md);
        assert!(tags.contains(&"入门".to_string()));
        assert!(tags.contains(&"工作流".to_string()));
        assert!(word_count(md) > 10);
    }
}
