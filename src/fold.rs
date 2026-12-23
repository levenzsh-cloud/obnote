//! Heading / list folding: pure interval computation over source
//! lines, UI-free and unit-tested (L2).
//!
//! A foldable header is a heading line or a list item that has
//! indented content below it. Folding hides the lines strictly
//! between the header and the end of its section:
//! - heading: until the next heading of the same or higher level
//!   (smaller `#` count); trailing blank lines before that heading
//!   stay visible so sections keep their breathing room.
//! - list item: until the first non-blank line whose indent is not
//!   deeper than the item's; blank lines are hidden only when deeper
//!   content follows them.
//!
//! Headings/list items inside fenced code blocks or YAML frontmatter
//! are not foldable. Fold state is a set of header line numbers per
//! note (persisted to `.obnote/folds.json` by the caller; stale line
//! numbers that no longer name a foldable header are pruned on use,
//! so editing a note can at worst drop a fold, never hide wrongly
//! beyond what the current text's own ranges say).

use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldKind {
    Heading(u8),
    /// Indent width in columns (tab = 4) of the list marker.
    List(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRange {
    /// 0-based header line (always visible).
    pub header: usize,
    /// Hidden lines are `header + 1 .. end` (end exclusive).
    pub end: usize,
    pub kind: FoldKind,
}

impl FoldRange {
    pub fn hidden_count(&self) -> usize {
        self.end.saturating_sub(self.header + 1)
    }
    pub fn hides(&self, line: usize) -> bool {
        line > self.header && line < self.end
    }
}

/// Indent width in columns; a tab counts as 4.
pub fn indent_width(line: &str) -> usize {
    let mut w = 0;
    for ch in line.chars() {
        match ch {
            ' ' => w += 1,
            '\t' => w += 4,
            _ => break,
        }
    }
    w
}

/// Heading level of a line (`#`..`######` + space), if any. Up to
/// three leading spaces are allowed (CommonMark); four is code.
pub fn heading_level(line: &str) -> Option<u8> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes)
        && (rest.len() == hashes || rest[hashes..].starts_with(' '))
    {
        Some(hashes as u8)
    } else {
        None
    }
}

/// True when the line is a list item (`-`, `*`, `+`, `1.`, `1)`),
/// including task items. `---` rules are not list items.
pub fn is_list_item(line: &str) -> bool {
    let rest = line.trim_start();
    if rest.starts_with("---") || rest.starts_with("***") {
        return false;
    }
    for bullet in ['-', '*', '+'] {
        if let Some(after) = rest.strip_prefix(bullet) {
            if after.starts_with(' ') || after.starts_with('\t') {
                return true;
            }
        }
    }
    let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let after = &rest[digits..];
        if after.starts_with(". ") || after.starts_with(") ") {
            return true;
        }
    }
    false
}

/// All foldable ranges in `text`, sorted by header line. Only
/// headers that actually hide at least one non-blank line appear.
pub fn foldable_ranges(text: &str) -> Vec<FoldRange> {
    let lines: Vec<&str> = text.split('\n').collect();
    let n = lines.len();
    // Lines inside frontmatter / fenced code are inert.
    let mut inert = vec![false; n];
    let mut i = 0;
    if n > 1 && lines[0].trim() == "---" {
        let mut j = 1;
        while j < n && lines[j].trim() != "---" && lines[j].trim() != "..." {
            j += 1;
        }
        if j < n {
            for flag in inert.iter_mut().take(j + 1) {
                *flag = true;
            }
            i = j + 1;
        }
    }
    let mut in_fence = false;
    while i < n {
        let trimmed = lines[i].trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            inert[i] = true;
            in_fence = !in_fence;
        } else if in_fence {
            inert[i] = true;
        }
        i += 1;
    }

    let mut out = Vec::new();
    for header in 0..n {
        if inert[header] {
            continue;
        }
        let line = lines[header];
        if let Some(level) = heading_level(line) {
            let mut end = n;
            for j in header + 1..n {
                if !inert[j] {
                    if let Some(other) = heading_level(lines[j]) {
                        if other <= level {
                            end = j;
                            break;
                        }
                    }
                }
            }
            // Trailing blank lines stay visible.
            let mut trimmed_end = end;
            while trimmed_end > header + 1 && lines[trimmed_end - 1].trim().is_empty() {
                trimmed_end -= 1;
            }
            if trimmed_end > header + 1 {
                out.push(FoldRange {
                    header,
                    end: trimmed_end,
                    kind: FoldKind::Heading(level),
                });
            }
        } else if is_list_item(line) {
            let indent = indent_width(line);
            let mut end = header + 1;
            let mut last_content = header + 1;
            let mut j = header + 1;
            while j < n {
                if lines[j].trim().is_empty() {
                    j += 1;
                    continue;
                }
                if indent_width(lines[j]) > indent {
                    j += 1;
                    last_content = j;
                } else {
                    break;
                }
            }
            end = end.max(last_content);
            if end > header + 1 {
                out.push(FoldRange {
                    header,
                    end,
                    kind: FoldKind::List(indent),
                });
            }
        }
    }
    out
}

/// The fold range whose header is `line`, if foldable.
pub fn range_at<'a>(ranges: &'a [FoldRange], line: usize) -> Option<&'a FoldRange> {
    ranges.iter().find(|r| r.header == line)
}

/// Set of hidden line numbers given the folded header lines.
/// Folded headers that are not foldable in the current text are
/// ignored (stale state after edits). Nested folds compose: an
/// outer fold hides inner headers too.
pub fn hidden_lines(text: &str, folded: &HashSet<usize>) -> BTreeSet<usize> {
    let mut hidden = BTreeSet::new();
    if folded.is_empty() {
        return hidden;
    }
    for range in foldable_ranges(text) {
        if folded.contains(&range.header) {
            for line in range.header + 1..range.end {
                hidden.insert(line);
            }
        }
    }
    hidden
}

/// Folded headers (from `folded`) whose range hides `line` — used to
/// unfold on jump-to-offset / find so the target becomes visible.
pub fn folds_hiding(text: &str, folded: &HashSet<usize>, line: usize) -> Vec<usize> {
    foldable_ranges(text)
        .into_iter()
        .filter(|r| folded.contains(&r.header) && r.hides(line))
        .map(|r| r.header)
        .collect()
}

/// Drop folded headers that are no longer foldable (after edits /
/// on load). Returns true when something was pruned.
pub fn prune_stale(text: &str, folded: &mut HashSet<usize>) -> bool {
    if folded.is_empty() {
        return false;
    }
    let valid: HashSet<usize> = foldable_ranges(text).iter().map(|r| r.header).collect();
    let before = folded.len();
    folded.retain(|h| valid.contains(h));
    folded.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded(lines: &[usize]) -> HashSet<usize> {
        lines.iter().copied().collect()
    }

    const DOC: &str = "# 标题\nintro\n## 甲\n甲一\n甲二\n### 甲子\n子内容\n## 乙\n乙内容\n# 二级外\n尾";

    #[test]
    fn heading_range_until_same_or_higher() {
        let ranges = foldable_ranges(DOC);
        let by_header: Vec<(usize, usize)> =
            ranges.iter().map(|r| (r.header, r.end)).collect();
        // # 标题 hides everything until the next H1 (line 9).
        assert!(by_header.contains(&(0, 9)), "{by_header:?}");
        // ## 甲 hides until ## 乙 (line 7), incl. the ### subsection.
        assert!(by_header.contains(&(2, 7)), "{by_header:?}");
        // ### 甲子 hides its one line.
        assert!(by_header.contains(&(5, 7)), "{by_header:?}");
        // ## 乙 hides until # 二级外.
        assert!(by_header.contains(&(7, 9)), "{by_header:?}");
        // Last heading hides to EOF.
        assert!(by_header.contains(&(9, 11)), "{by_header:?}");
    }

    #[test]
    fn heading_trailing_blanks_stay_visible_and_empty_section_not_foldable() {
        let text = "## 甲\n内容\n\n\n## 乙\n## 丙\n丙内容";
        let ranges = foldable_ranges(text);
        let headers: Vec<usize> = ranges.iter().map(|r| r.header).collect();
        assert_eq!(headers, vec![0, 5]);
        // 甲 hides only line 1; the two blank lines stay.
        assert_eq!(ranges[0].end, 2);
        assert_eq!(ranges[0].hidden_count(), 1);
    }

    #[test]
    fn list_fold_hides_deeper_items_only() {
        let text = "- 父\n  - 子一\n  - 子二\n    - 孙\n- 叔\n正文";
        let ranges = foldable_ranges(text);
        assert_eq!(ranges.len(), 2, "{ranges:?}");
        assert_eq!((ranges[0].header, ranges[0].end), (0, 4));
        assert_eq!(ranges[0].kind, FoldKind::List(0));
        // 子二 (line 2) folds the grandchild.
        assert_eq!((ranges[1].header, ranges[1].end), (2, 4));
        assert_eq!(ranges[1].kind, FoldKind::List(2));
        // 叔 has no children; not foldable.
        assert!(range_at(&ranges, 4).is_none());
    }

    #[test]
    fn list_fold_blank_lines_and_continuation() {
        // Blank line between children is hidden; trailing blank and
        // the following paragraph are not.
        let text = "- 父\n  - 子\n\n  续行\n\n段落";
        let ranges = foldable_ranges(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!((ranges[0].header, ranges[0].end), (0, 4));
        let hidden = hidden_lines(text, &folded(&[0]));
        assert_eq!(hidden, BTreeSet::from([1, 2, 3]));
    }

    #[test]
    fn ordered_and_task_items_fold() {
        let text = "1. 一\n   - [ ] 子任务\n2. 二";
        let ranges = foldable_ranges(text);
        assert_eq!(ranges.len(), 1);
        assert_eq!((ranges[0].header, ranges[0].end), (0, 2));
    }

    #[test]
    fn fences_and_frontmatter_are_inert() {
        let text = "---\n# 不是标题\n---\n# 真标题\n```\n# 代码里\n- 假列表\n  - 子\n```\n正文";
        let ranges = foldable_ranges(text);
        let headers: Vec<usize> = ranges.iter().map(|r| r.header).collect();
        assert_eq!(headers, vec![3], "{ranges:?}");
        // The fenced block belongs to the heading's section.
        assert_eq!(ranges[0].end, 10);
    }

    #[test]
    fn nested_folds_and_hidden_set() {
        let hidden = hidden_lines(DOC, &folded(&[2, 5]));
        // ## 甲 folded hides 3..7 (incl. ### header); inner fold is moot.
        assert_eq!(hidden, BTreeSet::from([3, 4, 5, 6]));
        let hidden = hidden_lines(DOC, &folded(&[5]));
        assert_eq!(hidden, BTreeSet::from([6]));
    }

    #[test]
    fn stale_folded_headers_ignored_and_pruned() {
        let mut set = folded(&[1, 2, 99]); // 1 = intro (not foldable)
        let hidden = hidden_lines(DOC, &set);
        assert_eq!(hidden, BTreeSet::from([3, 4, 5, 6]));
        assert!(prune_stale(DOC, &mut set));
        assert_eq!(set, folded(&[2]));
        assert!(!prune_stale(DOC, &mut set));
    }

    #[test]
    fn folds_hiding_for_unfold_on_jump() {
        assert_eq!(folds_hiding(DOC, &folded(&[0, 2]), 6), vec![0, 2]);
        assert!(folds_hiding(DOC, &folded(&[2]), 2).is_empty());
        assert!(folds_hiding(DOC, &folded(&[]), 6).is_empty());
    }

    #[test]
    fn heading_detection_edges() {
        assert_eq!(heading_level("# 标题"), Some(1));
        assert_eq!(heading_level("###### 六"), Some(6));
        assert_eq!(heading_level("####### 七"), None);
        assert_eq!(heading_level("#标签"), None);
        assert_eq!(heading_level("   ## 缩进三格"), Some(2));
        assert_eq!(heading_level("    ## 代码块"), None);
        assert!(!is_list_item("---"));
        assert!(is_list_item("- [x] 任务"));
        assert!(!is_list_item("-没有空格"));
    }
}
