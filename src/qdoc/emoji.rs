// Emoji id lookup for paste (`data-emoji-id` spans, Feishu callouts).
// Upstream reads a 225KB emoji-mart TSV (picker names/keywords); only
// the id -> character columns are ported here (`emoji_ids.tsv`, 29KB,
// extracted from quiet-md @36fbe1d, MIT; see THIRD_PARTY.md).
// `is_emoji` checks the table, as upstream does.

static IDS: &str = include_str!("emoji_ids.tsv");

/// The character for an emoji-mart id (`chestnut` -> 🌰).
pub fn by_id(id: &str) -> Option<&'static str> {
    IDS.lines().find_map(|l| {
        let (k, v) = l.split_once('\t')?;
        (k == id).then_some(v)
    })
}

/// Whether `s` is one of the table's emoji characters.
pub fn is_emoji(s: &str) -> bool {
    IDS.lines()
        .any(|l| l.split_once('\t').is_some_and(|(_, v)| v == s))
}
