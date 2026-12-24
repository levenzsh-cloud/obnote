//! Find & replace matching (L2): plain-text or regex search with a
//! case-sensitivity toggle, plus replacement expansion. Pure and
//! unit-tested; the editor applies the resulting ranges through its
//! undo stack (replace-all is a single undo step).
//!
//! Plain mode escapes the query, so `a.b` matches literally; regex
//! mode passes the query through and reports compile errors instead
//! of matching nothing silently. Zero-width regex matches are
//! skipped (replacing them would insert text at every position —
//! never what the user meant). Replacement text is literal in plain
//! mode; in regex mode `$1` / `$name` expand capture groups and
//! `$$` is a literal dollar (the `regex` crate's `expand` rules).

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub case_sensitive: bool,
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub range: Range<usize>,
    /// Replacement text for this match (groups already expanded).
    pub replacement: String,
}

fn build_regex(query: &str, opts: FindOptions) -> Result<regex::Regex, String> {
    let pattern = if opts.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!opts.case_sensitive)
        // ^/$ match line boundaries, like Obsidian/CodeMirror.
        .multi_line(true)
        .build()
        .map_err(|e| {
            // The crate's message is multi-line with a caret diagram;
            // keep the first informative line for the find bar.
            let msg = e.to_string();
            let line = msg
                .lines()
                .find(|l| l.contains("error:"))
                .unwrap_or("正则表达式无效")
                .trim()
                .to_string();
            format!("正则错误：{line}")
        })
}

/// All non-overlapping matches of `query` in `text`, with the
/// replacement for `replacement` pre-expanded per match. Empty
/// query matches nothing. Regex compile errors are returned.
pub fn find_all(
    text: &str,
    query: &str,
    replacement: &str,
    opts: FindOptions,
) -> Result<Vec<Match>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let re = build_regex(query, opts)?;
    let mut out = Vec::new();
    for caps in re.captures_iter(text) {
        let whole = caps.get(0).expect("group 0 always present");
        if whole.start() == whole.end() {
            continue; // zero-width: skip (see module docs)
        }
        let expanded = if opts.regex {
            let mut buf = String::new();
            caps.expand(replacement, &mut buf);
            buf
        } else {
            replacement.to_string()
        };
        out.push(Match {
            range: whole.start()..whole.end(),
            replacement: expanded,
        });
    }
    Ok(out)
}

/// Match ranges only (highlighting / counting).
pub fn find_ranges(
    text: &str,
    query: &str,
    opts: FindOptions,
) -> Result<Vec<Range<usize>>, String> {
    Ok(find_all(text, query, "", opts)?
        .into_iter()
        .map(|m| m.range)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> FindOptions {
        FindOptions::default()
    }
    fn case() -> FindOptions {
        FindOptions {
            case_sensitive: true,
            regex: false,
        }
    }
    fn re() -> FindOptions {
        FindOptions {
            case_sensitive: false,
            regex: true,
        }
    }

    #[test]
    fn plain_case_insensitive_by_default() {
        let m = find_ranges("Plugin 插件 plugin PLUGIN", "plugin", plain()).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], 0..6);
        let m = find_ranges("Plugin plugin", "plugin", case()).unwrap();
        assert_eq!(m, vec![7..13]);
    }

    #[test]
    fn plain_query_is_literal_not_regex() {
        let m = find_ranges("a.b axb a.b", "a.b", plain()).unwrap();
        assert_eq!(m.len(), 2);
        let m = find_ranges("a.b axb", "a.b", re()).unwrap();
        assert_eq!(m.len(), 2); // regex dot matches both
    }

    #[test]
    fn chinese_and_empty_query() {
        assert_eq!(
            find_ranges("插件系统与插件", "插件", plain())
                .unwrap()
                .len(),
            2
        );
        assert!(find_ranges("abc", "", plain()).unwrap().is_empty());
        assert!(find_ranges("abc", "不存在", plain()).unwrap().is_empty());
    }

    #[test]
    fn regex_groups_expand_in_replacement() {
        let m = find_all(
            "2026-12-23 与 2025-01-02",
            r"(\d{4})-(\d{2})-(\d{2})",
            "$1/$2/$3",
            re(),
        )
        .unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].replacement, "2026/12/23");
        assert_eq!(m[1].replacement, "2025/01/02");
        // Named groups + literal dollar.
        let m = find_all("价格 42", r"(?P<n>\d+)", "$$$n 元", re()).unwrap();
        assert_eq!(m[0].replacement, "$42 元");
    }

    #[test]
    fn plain_replacement_is_literal() {
        let m = find_all("a a", "a", "$1", plain()).unwrap();
        assert_eq!(m[0].replacement, "$1");
    }

    #[test]
    fn regex_error_is_reported() {
        let err = find_all("abc", "(", "x", re()).unwrap_err();
        assert!(err.contains("正则错误"), "{err}");
        // Same text in plain mode is a literal search, no error.
        assert!(find_all("a(b", "(", "x", plain()).is_ok());
    }

    #[test]
    fn zero_width_regex_matches_skipped() {
        // `x*` would match empty everywhere; only real x runs count.
        let m = find_ranges("abxxc", "x*", re()).unwrap();
        assert_eq!(m, vec![2..4]);
    }

    #[test]
    fn regex_case_toggle_and_anchors() {
        let opts = FindOptions {
            case_sensitive: true,
            regex: true,
        };
        assert_eq!(find_ranges("Ab ab", "ab", opts).unwrap().len(), 1);
        // Multi-line anchors: ^ matches at line starts.
        assert_eq!(find_ranges("甲\n乙\n甲", "^甲", re()).unwrap().len(), 2);
    }
}
