//! Editor core: text buffer, selection, undo/redo, IME composition state
//! machine, Markdown syntax spans and Live-Preview display mapping.
//!
//! This module is UI-free so every behaviour is unit-testable. The buffer
//! is a `String` plus on-demand line indexing; the public surface only
//! speaks byte offsets on char boundaries, so swapping in a rope later
//! does not change callers.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    Reading,
    LivePreview,
    Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    anchor: usize,
    head: usize,
}

pub struct EditorState {
    pub text: String,
    /// Selection anchor (fixed end) and head (moving end / caret).
    pub anchor: usize,
    pub head: usize,
    /// IME composition (marked) range, if composing. Marked text lives in
    /// the buffer (so it renders in place) but is not yet committed: it
    /// must not autosave and shortcuts are suspended while it exists.
    pub marked: Option<Range<usize>>,
    pub dirty: bool,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    merge_kind: Option<EditKind>,
}

impl EditorState {
    pub fn new(text: String) -> Self {
        EditorState {
            text,
            anchor: 0,
            head: 0,
            marked: None,
            dirty: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            merge_kind: None,
        }
    }

    pub fn selection(&self) -> Range<usize> {
        let (a, b) = if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        a..b
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    fn clamp(&self, offset: usize) -> usize {
        let mut o = offset.min(self.text.len());
        while o > 0 && !self.text.is_char_boundary(o) {
            o -= 1;
        }
        o
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    fn push_undo(&mut self, kind: EditKind) {
        // Consecutive single-character inserts / deletes merge into one
        // undo step (Obsidian/CodeMirror behaviour); anything else breaks
        // the merge run.
        let mergeable = matches!(kind, EditKind::Insert | EditKind::Delete);
        if !(mergeable && self.merge_kind == Some(kind)) {
            self.undo_stack.push(self.snapshot());
            if self.undo_stack.len() > 500 {
                self.undo_stack.remove(0);
            }
        }
        self.merge_kind = if mergeable { Some(kind) } else { None };
        self.redo_stack.clear();
    }

    /// Break undo merging (caret movement, focus change, save point...).
    pub fn break_merge(&mut self) {
        self.merge_kind = None;
    }

    fn replace(&mut self, range: Range<usize>, new_text: &str, kind: EditKind) {
        let start = self.clamp(range.start);
        let end = self.clamp(range.end).max(start);
        self.push_undo(kind);
        self.text.replace_range(start..end, new_text);
        self.head = start + new_text.len();
        self.anchor = self.head;
        self.dirty = true;
    }

    pub fn insert_text(&mut self, text: &str) {
        let kind = if text.chars().count() == 1 && text != "\n" {
            EditKind::Insert
        } else {
            EditKind::Other
        };
        let sel = self.selection();
        self.replace(sel, text, kind);
    }

    /// Enter key: continue lists / tasks / quotes like Obsidian. Pressing
    /// Enter on an empty list item exits the list instead.
    pub fn insert_newline(&mut self) {
        let sel = self.selection();
        if sel.start != sel.end {
            self.replace(sel, "\n", EditKind::Other);
            return;
        }
        let (line_start, line_end) = self.line_bounds(self.head);
        let line = &self.text[line_start..line_end];
        let prefix_len = self.head - line_start;
        if let Some((marker, content_start)) = list_marker(line) {
            if line[content_start..].trim().is_empty() && prefix_len >= content_start {
                // Empty item: remove the marker, keep indentation.
                let indent_len = line.len() - line.trim_start().len();
                let range = line_start + indent_len..line_end;
                self.replace(range, "", EditKind::Other);
                let at = self.head;
                self.replace(at..at, "\n", EditKind::Other);
                return;
            }
            if prefix_len >= content_start {
                let next = next_marker(&marker);
                let at = self.head;
                self.replace(at..at, &format!("\n{next}"), EditKind::Other);
                return;
            }
        }
        if let Some(quote) = quote_prefix(line) {
            if prefix_len >= quote.len() && !line[quote.len()..].trim().is_empty() {
                let at = self.head;
                self.replace(at..at, &format!("\n{quote}"), EditKind::Other);
                return;
            }
        }
        // Keep plain indentation.
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let at = self.head;
        if prefix_len >= indent.len() && !indent.is_empty() {
            self.replace(at..at, &format!("\n{indent}"), EditKind::Other);
        } else {
            self.replace(at..at, "\n", EditKind::Other);
        }
    }

    /// Ctrl/Cmd+Enter (Obsidian "Toggle checkbox status"): flip the
    /// task checkbox on the caret line, add one to a plain list item,
    /// or turn a plain line into an unchecked task. Caret stays put
    /// (shifted by any inserted prefix).
    pub fn toggle_task(&mut self) {
        let (line_start, line_end) = self.line_bounds(self.head);
        let line = self.text[line_start..line_end].to_string();
        let indent_len = line.len() - line.trim_start().len();
        let rest = &line[indent_len..];
        let (range, replacement): (Range<usize>, &str) =
            if let Some(marker_len) = ["- ", "* ", "+ "]
                .iter()
                .find(|m| rest.starts_with(**m))
                .map(|m| m.len())
            {
                let after = &rest[marker_len..];
                if after.starts_with("[ ] ") || after.starts_with("[ ]\t") {
                    let at = line_start + indent_len + marker_len + 1;
                    (at..at + 1, "x")
                } else if after.starts_with("[x] ") || after.starts_with("[X] ") {
                    let at = line_start + indent_len + marker_len + 1;
                    (at..at + 1, " ")
                } else {
                    let at = line_start + indent_len + marker_len;
                    (at..at, "[ ] ")
                }
            } else {
                let at = line_start + indent_len;
                (at..at, "- [ ] ")
            };
        let (anchor, head) = (self.anchor, self.head);
        let delta = replacement.len() as i64 - (range.end - range.start) as i64;
        let range_end = range.end;
        let shift = |pos: usize| -> usize {
            if pos >= range_end {
                (pos as i64 + delta).max(0) as usize
            } else {
                pos
            }
        };
        self.replace(range, replacement, EditKind::Other);
        self.anchor = shift(anchor);
        self.head = shift(head);
    }

    pub fn backspace(&mut self) {
        let sel = self.selection();
        if sel.start != sel.end {
            self.replace(sel, "", EditKind::Other);
        } else if sel.start > 0 {
            let prev = prev_grapheme(&self.text, sel.start);
            self.replace(prev..sel.start, "", EditKind::Delete);
        }
    }

    pub fn delete_forward(&mut self) {
        let sel = self.selection();
        if sel.start != sel.end {
            self.replace(sel, "", EditKind::Other);
        } else if sel.end < self.text.len() {
            let next = next_grapheme(&self.text, sel.end);
            self.replace(sel.end..next, "", EditKind::Delete);
        }
    }

    /// Tab: indent selected lines (or insert two spaces at caret).
    pub fn indent(&mut self) {
        let sel = self.selection();
        let (first, _) = self.line_bounds(sel.start);
        if sel.start == sel.end {
            self.replace(sel, "  ", EditKind::Other);
            return;
        }
        self.push_undo(EditKind::Other);
        let mut pos = first;
        let mut added = 0usize;
        while pos < sel.end + added {
            self.text.insert_str(pos, "  ");
            added += 2;
            match self.text[pos..].find('\n') {
                Some(i) => pos += i + 1,
                None => break,
            }
            if pos >= sel.end + added {
                break;
            }
        }
        self.anchor = sel.start + 2;
        self.head = sel.end + added;
        self.dirty = true;
    }

    pub fn outdent(&mut self) {
        let sel = self.selection();
        let (first, _) = self.line_bounds(sel.start);
        self.push_undo(EditKind::Other);
        let mut pos = first;
        let mut removed_total = 0usize;
        let mut first_removed = 0usize;
        loop {
            let line = &self.text[pos..];
            let remove = if line.starts_with("  ") {
                2
            } else if line.starts_with(' ') || line.starts_with('\t') {
                1
            } else {
                0
            };
            if remove > 0 {
                self.text.replace_range(pos..pos + remove, "");
                if pos == first {
                    first_removed = remove;
                }
                removed_total += remove;
            }
            match self.text[pos..].find('\n') {
                Some(i) => {
                    pos += i + 1;
                    if pos >= sel.end.saturating_sub(removed_total) && sel.start != sel.end {
                        break;
                    }
                    if sel.start == sel.end {
                        break;
                    }
                }
                None => break,
            }
        }
        self.anchor = sel.start.saturating_sub(first_removed).max(first);
        self.head = sel.end.saturating_sub(removed_total).max(self.anchor);
        if sel.start == sel.end {
            self.anchor = self.head;
        }
        self.dirty = true;
    }

    /// Wrap/unwrap selection with a Markdown marker (**, *).
    pub fn wrap_selection(&mut self, marker: &str) {
        let sel = self.selection();
        let m = marker.len();
        if sel.start >= m
            && sel.end + m <= self.text.len()
            && &self.text[sel.start - m..sel.start] == marker
            && &self.text[sel.end..sel.end + m] == marker
        {
            self.push_undo(EditKind::Other);
            self.text.replace_range(sel.end..sel.end + m, "");
            self.text.replace_range(sel.start - m..sel.start, "");
            self.anchor = sel.start - m;
            self.head = sel.end - m;
        } else {
            let inner = self.text[sel.clone()].to_string();
            self.replace(sel.clone(), &format!("{marker}{inner}{marker}"), EditKind::Other);
            self.anchor = sel.start + m;
            self.head = sel.end + m;
        }
        self.dirty = true;
    }

    pub fn undo(&mut self) {
        if let Some(snap) = self.undo_stack.pop() {
            self.redo_stack.push(self.snapshot());
            self.text = snap.text;
            self.anchor = snap.anchor;
            self.head = snap.head;
            self.marked = None;
            self.dirty = true;
            self.merge_kind = None;
        }
    }

    pub fn redo(&mut self) {
        if let Some(snap) = self.redo_stack.pop() {
            self.undo_stack.push(self.snapshot());
            self.text = snap.text;
            self.anchor = snap.anchor;
            self.head = snap.head;
            self.marked = None;
            self.dirty = true;
            self.merge_kind = None;
        }
    }

    // ---- caret movement -------------------------------------------------

    fn set_head(&mut self, offset: usize, extend: bool) {
        self.head = self.clamp(offset);
        if !extend {
            self.anchor = self.head;
        }
        self.break_merge();
    }

    pub fn move_left(&mut self, extend: bool) {
        let sel = self.selection();
        if !extend && sel.start != sel.end {
            self.set_head(sel.start, false);
        } else if self.head > 0 {
            let p = prev_grapheme(&self.text, self.head);
            self.set_head(p, extend);
        }
    }

    pub fn move_right(&mut self, extend: bool) {
        let sel = self.selection();
        if !extend && sel.start != sel.end {
            self.set_head(sel.end, false);
        } else if self.head < self.text.len() {
            let n = next_grapheme(&self.text, self.head);
            self.set_head(n, extend);
        }
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let target = word_left(&self.text, self.head);
        self.set_head(target, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let target = word_right(&self.text, self.head);
        self.set_head(target, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        let (start, _) = self.line_bounds(self.head);
        // Home toggles between first non-whitespace and column 0.
        let line = &self.text[start..self.line_bounds(self.head).1];
        let first_non_ws = start + (line.len() - line.trim_start().len());
        let target = if self.head == first_non_ws { start } else { first_non_ws };
        self.set_head(target, extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let (_, end) = self.line_bounds(self.head);
        self.set_head(end, extend);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.set_head(0, extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        let end = self.text.len();
        self.set_head(end, extend);
    }

    /// Move caret to an absolute offset (mouse).
    pub fn set_caret(&mut self, offset: usize, extend: bool) {
        self.set_head(offset, extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.head = self.text.len();
        self.break_merge();
    }

    pub fn select_word_at(&mut self, offset: usize) {
        let (s, e) = word_bounds(&self.text, self.clamp(offset));
        self.anchor = s;
        self.head = e;
        self.break_merge();
    }

    pub fn select_line_at(&mut self, offset: usize) {
        let (s, e) = self.line_bounds(self.clamp(offset));
        self.anchor = s;
        self.head = e;
        self.break_merge();
    }

    // ---- lines ----------------------------------------------------------

    /// (start, end) byte range of the logical line containing `offset`;
    /// end excludes the newline.
    pub fn line_bounds(&self, offset: usize) -> (usize, usize) {
        let offset = self.clamp(offset);
        let start = self.text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = self.text[offset..]
            .find('\n')
            .map(|i| offset + i)
            .unwrap_or(self.text.len());
        (start, end)
    }

    #[allow(dead_code)]
    pub fn line_starts(&self) -> Vec<usize> {
        let mut starts = vec![0];
        for (i, b) in self.text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        starts
    }

    #[allow(dead_code)]
    pub fn line_index(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].matches('\n').count()
    }

    // ---- IME composition ------------------------------------------------
    //
    // State machine: idle --replace_and_mark--> composing(marked range)
    // composing --replace_and_mark--> composing (range replaced in place)
    // composing --replace_text(commit)--> idle (one undo step for the
    // whole composition) ; composing --cancel--> idle (marked removed);
    // composing --unmark--> idle (marked kept, one undo step).
    //
    // While composing, the pre-composition snapshot is held aside so the
    // intermediate marked updates never enter the undo stack or autosave.

    /// Begin or update composition. `range` is the UTF-8 range to replace
    /// (None = current marked range, else selection). `selected` is the
    /// caret/selection inside the new marked text, relative to its start.
    pub fn set_marked(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        selected: Option<Range<usize>>,
    ) {
        let target = match range {
            Some(r) => self.clamp(r.start)..self.clamp(r.end),
            None => self.marked.clone().unwrap_or_else(|| self.selection()),
        };
        if self.marked.is_none() {
            // First marked update: stash undo snapshot now, but only
            // commit it to the stack when composition finishes.
            self.push_undo(EditKind::Other);
            self.merge_kind = None;
        }
        let start = target.start;
        self.text.replace_range(target, new_text);
        let end = start + new_text.len();
        self.marked = Some(start..end);
        match selected {
            Some(sel) => {
                self.anchor = self.clamp(start + sel.start.min(new_text.len()));
                self.head = self.clamp(start + sel.end.min(new_text.len()));
            }
            None => {
                self.anchor = end;
                self.head = end;
            }
        }
        self.dirty = true;
    }

    /// Commit composition (or plain text input when not composing).
    /// `range` None replaces marked range / selection.
    pub fn commit_text(&mut self, range: Option<Range<usize>>, text: &str) {
        if self.marked.is_some() {
            let target = match range {
                Some(r) => self.clamp(r.start)..self.clamp(r.end),
                None => self.marked.clone().unwrap(),
            };
            // Undo snapshot was already pushed at composition start.
            let start = target.start;
            self.text.replace_range(target, text);
            self.marked = None;
            self.head = start + text.len();
            self.anchor = self.head;
            self.dirty = true;
            self.merge_kind = None;
        } else {
            match range {
                Some(r) => self.replace(r, text, EditKind::Other),
                None => self.insert_text(text),
            }
        }
    }

    /// Cancel composition: remove marked text, restore caret, and drop
    /// the stashed undo snapshot if nothing else changed.
    pub fn cancel_marked(&mut self) {
        if let Some(marked) = self.marked.take() {
            self.text.replace_range(marked.clone(), "");
            self.anchor = marked.start;
            self.head = marked.start;
            // Composition never committed: pop the snapshot pushed at
            // composition start so cancel is not an undoable edit.
            self.undo_stack.pop();
            self.dirty = true;
        }
    }

    /// Unmark: keep the marked text as committed (one undo step, already
    /// snapshotted at composition start).
    pub fn unmark(&mut self) {
        if self.marked.take().is_some() {
            self.dirty = true;
            self.merge_kind = None;
        }
    }

    // ---- UTF-16 (IME / platform ranges are UTF-16 code units) -----------

    pub fn byte_to_utf16(&self, byte: usize) -> usize {
        self.text[..self.clamp(byte)].encode_utf16().count()
    }

    pub fn utf16_to_byte(&self, utf16: usize) -> usize {
        let mut units = 0usize;
        for (i, ch) in self.text.char_indices() {
            if units >= utf16 {
                return i;
            }
            units += ch.len_utf16();
        }
        self.text.len()
    }

    pub fn text_for_utf16_range(&self, range: Range<usize>) -> Option<String> {
        let start = self.utf16_to_byte(range.start);
        let end = self.utf16_to_byte(range.end);
        if start > end || end > self.text.len() {
            return None;
        }
        Some(self.text[start..end].to_string())
    }
}

// ---- grapheme-ish boundaries ---------------------------------------------
// Full UAX #29 segmentation is out of scope; this covers combining marks,
// variation selectors, emoji modifiers and ZWJ sequences, which is what
// backspace/caret movement must not split in practice.

fn is_extend(ch: char) -> bool {
    matches!(ch,
        '\u{0300}'..='\u{036f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}'
        | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0100}'..='\u{e01ef}')
}

pub fn prev_grapheme(text: &str, offset: usize) -> usize {
    let mut chars = text[..offset].char_indices().rev();
    match chars.next() {
        None => 0,
        Some((mut i, _)) => {
            // Walk back over extenders and ZWJ-joined sequences.
            loop {
                let before = &text[..i];
                let mut it = before.char_indices().rev();
                match it.next() {
                    Some((j, ch)) if is_extend(text[i..].chars().next().unwrap_or(' ')) => {
                        i = j;
                        let _ = ch;
                    }
                    Some((j, '\u{200d}')) => {
                        // ZWJ joins previous grapheme.
                        match text[..j].char_indices().rev().next() {
                            Some((k, _)) => i = k,
                            None => {
                                i = j;
                                break;
                            }
                        }
                    }
                    _ => break,
                }
            }
            i
        }
    }
}

pub fn next_grapheme(text: &str, offset: usize) -> usize {
    let mut it = text[offset..].char_indices();
    match it.next() {
        None => text.len(),
        Some((_, ch)) => {
            let mut end = offset + ch.len_utf8();
            loop {
                let rest = &text[end..];
                let mut chars = rest.chars();
                match chars.next() {
                    Some(c) if is_extend(c) => end += c.len_utf8(),
                    Some('\u{200d}') => {
                        end += '\u{200d}'.len_utf8();
                        if let Some(c) = text[end..].chars().next() {
                            end += c.len_utf8();
                        }
                    }
                    _ => break,
                }
            }
            end
        }
    }
}

// ---- words ----------------------------------------------------------------

#[derive(PartialEq, Clone, Copy)]
enum CharClass {
    Space,
    Word,  // alphanumeric + underscore
    Cjk,   // each run of CJK is a word
    Punct,
}

fn char_class(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if ch.is_alphanumeric() && (ch as u32) < 0x2e80 {
        CharClass::Word
    } else if (ch as u32) >= 0x2e80 {
        CharClass::Cjk
    } else {
        CharClass::Punct
    }
}

pub fn word_left(text: &str, offset: usize) -> usize {
    let mut i = offset;
    // Skip spaces, then consume one class run.
    while i > 0 {
        let p = prev_grapheme(text, i);
        if char_class(text[p..i].chars().next().unwrap()) == CharClass::Space {
            i = p;
        } else {
            break;
        }
    }
    if i == 0 {
        return 0;
    }
    let class = char_class(text[prev_grapheme(text, i)..i].chars().next().unwrap());
    while i > 0 {
        let p = prev_grapheme(text, i);
        if char_class(text[p..i].chars().next().unwrap()) == class {
            i = p;
        } else {
            break;
        }
    }
    i
}

pub fn word_right(text: &str, offset: usize) -> usize {
    let mut i = offset;
    while i < text.len() {
        let n = next_grapheme(text, i);
        if char_class(text[i..n].chars().next().unwrap()) == CharClass::Space {
            i = n;
        } else {
            break;
        }
    }
    if i >= text.len() {
        return text.len();
    }
    let class = char_class(text[i..].chars().next().unwrap());
    while i < text.len() {
        let n = next_grapheme(text, i);
        if char_class(text[i..n].chars().next().unwrap()) == class {
            i = n;
        } else {
            break;
        }
    }
    i
}

pub fn word_bounds(text: &str, offset: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let offset = offset.min(text.len());
    let probe = if offset == text.len() {
        prev_grapheme(text, offset)
    } else {
        offset
    };
    let class = char_class(text[probe..].chars().next().unwrap_or(' '));
    if class == CharClass::Space {
        return (offset, offset);
    }
    let mut start = probe;
    while start > 0 {
        let p = prev_grapheme(text, start);
        if char_class(text[p..start].chars().next().unwrap()) == class {
            start = p;
        } else {
            break;
        }
    }
    let mut end = probe;
    while end < text.len() {
        let n = next_grapheme(text, end);
        if char_class(text[end..n].chars().next().unwrap()) == class {
            end = n;
        } else {
            break;
        }
    }
    (start, end)
}

// ---- list / quote prefixes -------------------------------------------------

/// Returns (full marker incl. indent, content start offset in line).
fn list_marker(line: &str) -> Option<(String, usize)> {
    let indent_len = line.len() - line.trim_start().len();
    let rest = &line[indent_len..];
    // Task / bullet: -, *, + optionally followed by [ ] / [x]
    for bullet in ['-', '*', '+'] {
        if let Some(after) = rest.strip_prefix(bullet) {
            if let Some(task) = after.strip_prefix(" [ ] ").or_else(|| after.strip_prefix(" [x] ")).or_else(|| after.strip_prefix(" [X] ")) {
                let content = line.len() - task.len();
                return Some((line[..content].to_string(), content));
            }
            if let Some(content) = after.strip_prefix(' ') {
                let content_start = line.len() - content.len();
                // "---" is a rule, not a list.
                if rest.starts_with("---") {
                    return None;
                }
                return Some((line[..content_start].to_string(), content_start));
            }
        }
    }
    // Ordered: 1. or 1)
    let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).map(|c| c.len_utf8()).sum();
    if digits > 0 {
        let after = &rest[digits..];
        if after.starts_with(". ") || after.starts_with(") ") {
            let content_start = indent_len + digits + 2;
            return Some((line[..content_start].to_string(), content_start));
        }
    }
    None
}

fn next_marker(marker: &str) -> String {
    // Task items continue unchecked.
    let marker = marker
        .replace("[x]", "[ ]")
        .replace("[X]", "[ ]");
    // Ordered items increment.
    let indent_len = marker.len() - marker.trim_start().len();
    let rest = &marker[indent_len..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        if let Ok(n) = digits.parse::<u64>() {
            let suffix = &rest[digits.len()..];
            return format!("{}{}{}", &marker[..indent_len], n + 1, suffix);
        }
    }
    marker
}

fn quote_prefix(line: &str) -> Option<String> {
    let indent_len = line.len() - line.trim_start().len();
    let rest = &line[indent_len..];
    if rest.starts_with("> ") {
        Some(line[..indent_len + 2].to_string())
    } else if rest == ">" {
        Some(line.to_string())
    } else {
        None
    }
}

// ---- syntax spans + Live Preview display mapping ---------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Text,
    Heading(u8),
    Bold,
    Italic,
    Code,
    Link,
    Tag,
    Quote,
    Marker,
    Highlight,
    Strike,
}

/// One logical line prepared for display. In Live Preview (non-caret
/// lines) Markdown markers are hidden: `text` is what renders and `map`
/// translates each display byte offset back to a source offset relative
/// to the line start. In source mode / caret line, text == source.
pub struct DisplayLine {
    pub text: String,
    /// map[display_byte] = source byte (relative), len = text.len()+1.
    pub map: Vec<usize>,
    pub spans: Vec<(Range<usize>, SpanKind)>,
}

impl DisplayLine {
    #[allow(dead_code)]
    pub fn display_to_source(&self, display: usize) -> usize {
        let d = display.min(self.text.len());
        self.map[d]
    }
    pub fn source_to_display(&self, source: usize) -> usize {
        // First display offset whose source >= target.
        match self.map.iter().position(|&s| s >= source) {
            Some(i) => i,
            None => self.text.len(),
        }
    }
}

struct LineBuilder {
    text: String,
    map: Vec<usize>,
    spans: Vec<(Range<usize>, SpanKind)>,
}

impl LineBuilder {
    fn new() -> Self {
        LineBuilder { text: String::new(), map: vec![0], spans: Vec::new() }
    }
    fn push(&mut self, source: &str, source_start: usize, kind: SpanKind) {
        if source.is_empty() {
            return;
        }
        let start = self.text.len();
        for (i, ch) in source.char_indices() {
            for _ in 0..ch.len_utf8() {
                self.map.push(source_start + i + ch.len_utf8());
            }
            // map[display] should be the source offset of that byte; fix
            // the entries for this char to point at its start..end ramp.
            let base = self.text.len() + i;
            for k in 0..ch.len_utf8() {
                self.map[base + k] = source_start + i + k;
            }
        }
        self.text.push_str(source);
        self.map[self.text.len()] = source_start + source.len();
        self.spans.push((start..self.text.len(), kind));
    }
    fn skip_to(&mut self, source_offset: usize) {
        // Hidden marker: display caret at this point maps past the marker.
        if let Some(last) = self.map.last_mut() {
            *last = source_offset;
        }
    }
}

/// Build the display form of one source line.
/// `hide_markers`: Live Preview on a non-caret line.
pub fn display_line(line: &str, hide_markers: bool) -> DisplayLine {
    let mut b = LineBuilder::new();
    let rest = line;

    // Heading
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && rest[hashes..].starts_with(' ') {
        if hide_markers {
            b.skip_to(hashes + 1);
        } else {
            b.push(&rest[..hashes + 1], 0, SpanKind::Marker);
        }
        let base = hashes + 1;
        inline_spans(&mut b, &rest[base..], base, hide_markers, SpanKind::Heading(hashes as u8));
        return finish(b, line.len());
    }
    // Quote / callout
    if rest.starts_with("> ") || rest == ">" {
        let qlen = if rest.starts_with("> ") { 2 } else { 1 };
        if hide_markers {
            b.push("│ ", 0, SpanKind::Quote);
            b.skip_to(qlen);
        } else {
            b.push(&rest[..qlen], 0, SpanKind::Marker);
        }
        let base = qlen;
        inline_spans(&mut b, &rest[base..], base, hide_markers, SpanKind::Quote);
        return finish(b, line.len());
    }
    // List marker stays visible in both modes (Obsidian shows the bullet).
    if let Some((marker, content_start)) = list_marker(line) {
        if hide_markers {
            // Render "- " as a bullet, task checkbox as a box glyph.
            let indent_len = marker.len() - marker.trim_start().len();
            if indent_len > 0 {
                b.push(&marker[..indent_len], 0, SpanKind::Text);
            }
            let m = &marker[indent_len..];
            if m.contains("[x]") || m.contains("[X]") {
                b.push("☑ ", indent_len, SpanKind::Marker);
            } else if m.contains("[ ]") {
                b.push("☐ ", indent_len, SpanKind::Marker);
            } else if m.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                b.push(m, indent_len, SpanKind::Marker);
            } else {
                b.push("• ", indent_len, SpanKind::Marker);
            }
            b.skip_to(content_start);
        } else {
            b.push(&marker, 0, SpanKind::Marker);
        }
        inline_spans(&mut b, &line[content_start..], content_start, hide_markers, SpanKind::Text);
        return finish(b, line.len());
    }
    inline_spans(&mut b, rest, 0, hide_markers, SpanKind::Text);
    finish(b, line.len())
}

fn finish(mut b: LineBuilder, source_len: usize) -> DisplayLine {
    if b.text.is_empty() {
        b.map = vec![source_len];
    } else {
        b.map.truncate(b.text.len() + 1);
        if let Some(last) = b.map.last_mut() {
            if *last < source_len && b.text.len() == source_len {
                *last = source_len;
            }
        }
    }
    DisplayLine { text: b.text, map: b.map, spans: b.spans }
}

fn inline_spans(
    b: &mut LineBuilder,
    text: &str,
    base: usize,
    hide: bool,
    default_kind: SpanKind,
) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut plain_start = 0usize;
    let flush_plain = |b: &mut LineBuilder, upto: usize, from: usize| {
        if upto > from {
            b.push(&text[from..upto], base + from, default_kind);
        }
    };
    while i < text.len() {
        let rest = &text[i..];
        // **bold**, ==highlight==, ~~strike~~
        let mut handled = false;
        for (marker, kind) in [
            ("**", SpanKind::Bold),
            ("==", SpanKind::Highlight),
            ("~~", SpanKind::Strike),
        ] {
            if rest.starts_with(marker) {
                if let Some(end) = rest[marker.len()..].find(marker) {
                    if end > 0 {
                        flush_plain(b, i, plain_start);
                        let inner_start = i + marker.len();
                        let inner_end = inner_start + end;
                        if hide {
                            b.skip_to(base + inner_start);
                        } else {
                            b.push(marker, base + i, SpanKind::Marker);
                        }
                        b.push(&text[inner_start..inner_end], base + inner_start, kind);
                        if hide {
                            b.skip_to(base + inner_end + marker.len());
                        } else {
                            b.push(marker, base + inner_end, SpanKind::Marker);
                        }
                        i = inner_end + marker.len();
                        plain_start = i;
                        handled = true;
                    }
                }
            }
            if handled {
                break;
            }
        }
        if handled {
            continue;
        }
        // *italic* / _italic_
        if (rest.starts_with('*') || rest.starts_with('_')) && !rest.starts_with("**") {
            let marker = &rest[..1];
            if let Some(end) = rest[1..].find(marker) {
                if end > 0 {
                    flush_plain(b, i, plain_start);
                    if hide {
                        b.skip_to(base + i + 1);
                    } else {
                        b.push(marker, base + i, SpanKind::Marker);
                    }
                    b.push(&text[i + 1..i + 1 + end], base + i + 1, SpanKind::Italic);
                    if hide {
                        b.skip_to(base + i + end + 2);
                    } else {
                        b.push(marker, base + i + 1 + end, SpanKind::Marker);
                    }
                    i = i + end + 2;
                    plain_start = i;
                    continue;
                }
            }
        }
        // `code`
        if rest.starts_with('`') {
            if let Some(end) = rest[1..].find('`') {
                if end > 0 {
                    flush_plain(b, i, plain_start);
                    if hide {
                        b.skip_to(base + i + 1);
                    } else {
                        b.push("`", base + i, SpanKind::Marker);
                    }
                    b.push(&text[i + 1..i + 1 + end], base + i + 1, SpanKind::Code);
                    if hide {
                        b.skip_to(base + i + end + 2);
                    } else {
                        b.push("`", base + i + 1 + end, SpanKind::Marker);
                    }
                    i = i + end + 2;
                    plain_start = i;
                    continue;
                }
            }
        }
        // [[wikilink]] / [[target|alias]]
        if rest.starts_with("[[") {
            if let Some(end) = rest[2..].find("]]") {
                let inner = &rest[2..2 + end];
                flush_plain(b, i, plain_start);
                if hide {
                    let label = inner.rsplit('|').next().unwrap_or(inner);
                    let label_off = inner.len() - label.len();
                    b.skip_to(base + i + 2 + label_off);
                    b.push(label, base + i + 2 + label_off, SpanKind::Link);
                    b.skip_to(base + i + end + 4);
                } else {
                    b.push("[[", base + i, SpanKind::Marker);
                    b.push(inner, base + i + 2, SpanKind::Link);
                    b.push("]]", base + i + 2 + end, SpanKind::Marker);
                }
                i = i + end + 4;
                plain_start = i;
                continue;
            }
        }
        // [label](url)
        if rest.starts_with('[') {
            if let Some(close) = rest.find("](") {
                if let Some(end) = rest[close..].find(')') {
                    flush_plain(b, i, plain_start);
                    if hide {
                        b.skip_to(base + i + 1);
                        b.push(&rest[1..close], base + i + 1, SpanKind::Link);
                        b.skip_to(base + i + close + end + 1);
                    } else {
                        b.push("[", base + i, SpanKind::Marker);
                        b.push(&rest[1..close], base + i + 1, SpanKind::Link);
                        b.push(&rest[close..close + end + 1], base + i + close, SpanKind::Marker);
                    }
                    i = i + close + end + 1;
                    plain_start = i;
                    continue;
                }
            }
        }
        // #tag (not at line start heading, requires word char after #)
        if rest.starts_with('#')
            && rest[1..].chars().next().map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false)
            && (i == 0 || bytes[i - 1] == b' ')
        {
            let len: usize = rest
                .chars()
                .take_while(|c| *c == '#' || c.is_alphanumeric() || *c == '_' || *c == '/' || *c == '-')
                .map(|c| c.len_utf8())
                .sum();
            flush_plain(b, i, plain_start);
            b.push(&rest[..len], base + i, SpanKind::Tag);
            i += len;
            plain_start = i;
            continue;
        }
        i += rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    flush_plain(b, text.len(), plain_start);
}

// ---- link / task hit-testing (reading + Live Preview clicks) -------------

/// A clickable inline target found on one source line.
#[derive(Debug, Clone, PartialEq)]
pub enum InlineTarget {
    /// `[[target]]` / `[[target|alias]]` / `[[target#heading]]`.
    Wiki { target: String, anchor: Option<String> },
    /// `[label](url)` or a bare URL. `external` = http(s)/mailto.
    Url { url: String, external: bool },
    /// `#tag`.
    Tag { tag: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineHit {
    /// Byte range within the line that is clickable (label only in
    /// Live Preview display terms; source range here).
    pub range: Range<usize>,
    pub target: InlineTarget,
}

/// Find the clickable link/tag covering byte offset `col` in `line`.
/// Returns None on plain text, inside code spans, or on markers that
/// are not part of the label… except the full `[[…]]` source range is
/// clickable in source/caret-line display (Obsidian follows there too
/// with Ctrl; plain-click follow is decided by the caller/mode).
pub fn link_at(line: &str, col: usize) -> Option<InlineHit> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < line.len() {
        let rest = &line[i..];
        // Code span: skip contents.
        if rest.starts_with('`') && !rest.starts_with("```") {
            if let Some(end) = rest[1..].find('`') {
                i += end + 2;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("[[") {
            if let Some(end) = after.find("]]") {
                let inner = &after[..end];
                let (target_part, _label) = match inner.split_once('|') {
                    Some((t, l)) => (t, Some(l)),
                    None => (inner, None),
                };
                let (target, anchor) = match target_part.split_once('#') {
                    Some((t, a)) => (t.trim().to_string(), Some(a.trim().to_string())),
                    None => (target_part.trim().to_string(), None),
                };
                let range = i..i + end + 4;
                if range.contains(&col) && !target.is_empty() {
                    return Some(InlineHit {
                        range,
                        target: InlineTarget::Wiki { target, anchor },
                    });
                }
                i = range.end;
                continue;
            }
        }
        if rest.starts_with('[') && !rest.starts_with("[[") {
            if let Some(close) = rest.find("](") {
                if close > 1 {
                    if let Some(end) = rest[close + 2..].find(')') {
                        let url = rest[close + 2..close + 2 + end]
                            .trim()
                            .trim_matches(|c| c == '<' || c == '>')
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .to_string();
                        let range = i..i + close + 2 + end + 1;
                        if range.contains(&col) && !url.is_empty() {
                            let external = crate::markdown::is_external_url(&url);
                            return Some(InlineHit {
                                range,
                                target: InlineTarget::Url { url, external },
                            });
                        }
                        i = range.end;
                        continue;
                    }
                }
            }
        }
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'(')
        {
            let raw: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != '<' && *c != '>')
                .collect();
            let url = raw
                .trim_end_matches(|c| matches!(c, '.' | ',' | ';' | ')' | '。' | '，'))
                .to_string();
            let range = i..i + url.len();
            if range.contains(&col) && url.len() > 8 {
                return Some(InlineHit {
                    range,
                    target: InlineTarget::Url { url, external: true },
                });
            }
            i = range.end.max(i + 1);
            continue;
        }
        if rest.starts_with('#')
            && (i == 0 || bytes[i - 1] == b' ')
            && rest[1..]
                .chars()
                .next()
                .map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false)
        {
            let len: usize = rest
                .chars()
                .take_while(|c| {
                    *c == '#' || c.is_alphanumeric() || *c == '_' || *c == '/' || *c == '-'
                })
                .map(|c| c.len_utf8())
                .sum();
            let range = i..i + len;
            // A heading marker (`# 标题`) has a space after #, excluded
            // above; a lone tag at line start is still a tag.
            if range.contains(&col) {
                return Some(InlineHit {
                    range: range.clone(),
                    target: InlineTarget::Tag {
                        tag: line[range.start + 1..range.end].to_string(),
                    },
                });
            }
            i = range.end;
            continue;
        }
        i += rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    None
}

/// Byte range of the `[ ]`/`[x]` checkbox on a task line, if any.
pub fn task_checkbox_range(line: &str) -> Option<Range<usize>> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    for bullet in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(bullet) {
            if after.starts_with("[ ] ") || after.starts_with("[x] ") || after.starts_with("[X] ") {
                let start = indent + bullet.len();
                return Some(start..start + 3);
            }
        }
    }
    None
}

/// Flip the task checkbox on 0-based `line_no` of `text`.
/// Returns the new text, or None when that line is not a task.
pub fn toggle_task_line(text: &str, line_no: usize) -> Option<String> {
    let mut offset = 0usize;
    for (i, line) in text.split('\n').enumerate() {
        if i == line_no {
            let range = task_checkbox_range(line)?;
            let mut out = text.to_string();
            let at = offset + range.start + 1;
            let cur = out.as_bytes()[at];
            out.replace_range(at..at + 1, if cur == b' ' { "x" } else { " " });
            return Some(out);
        }
        offset += line.len() + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str, caret: usize) -> EditorState {
        let mut e = EditorState::new(text.to_string());
        e.anchor = caret;
        e.head = caret;
        e
    }

    #[test]
    fn insert_and_selection_replace() {
        let mut e = ed("hello world", 5);
        e.insert_text("!");
        assert_eq!(e.text, "hello! world");
        e.anchor = 0;
        e.head = 5;
        e.insert_text("你好");
        assert_eq!(e.text, "你好! world");
        assert_eq!(e.head, "你好".len());
    }

    #[test]
    fn undo_merges_consecutive_typing() {
        let mut e = ed("", 0);
        for ch in ["你", "好", "世", "界"] {
            e.insert_text(ch);
        }
        assert_eq!(e.text, "你好世界");
        e.undo();
        assert_eq!(e.text, "");
        e.redo();
        assert_eq!(e.text, "你好世界");
        // Movement breaks merging.
        e.move_left(false);
        e.insert_text("x");
        e.undo();
        assert_eq!(e.text, "你好世界");
    }

    #[test]
    fn backspace_chinese_and_combining() {
        let mut e = ed("中文e\u{301}👍🏽", "中文e\u{301}👍🏽".len());
        e.backspace(); // emoji + modifier as one
        assert_eq!(e.text, "中文e\u{301}");
        e.backspace(); // e + combining acute as one
        assert_eq!(e.text, "中文");
        e.backspace();
        assert_eq!(e.text, "中");
    }

    #[test]
    fn word_jump_mixed() {
        let text = "hello 世界 test";
        assert_eq!(word_right(text, 0), 5);
        assert_eq!(word_right(text, 5), "hello 世界".len());
        assert_eq!(word_left(text, text.len()), "hello 世界 ".len());
        assert_eq!(word_left(text, "hello 世界".len()), "hello ".len());
    }

    #[test]
    fn list_continuation() {
        let mut e = ed("- 第一项", "- 第一项".len());
        e.insert_newline();
        assert_eq!(e.text, "- 第一项\n- ");
        e.insert_text("第二项");
        e.insert_newline();
        assert_eq!(e.text, "- 第一项\n- 第二项\n- ");
        // Enter on empty item exits list.
        e.insert_newline();
        assert_eq!(e.text, "- 第一项\n- 第二项\n\n");
    }

    #[test]
    fn task_and_ordered_continuation() {
        let mut e = ed("- [x] 完成", "- [x] 完成".len());
        e.insert_newline();
        assert_eq!(e.text, "- [x] 完成\n- [ ] ");
        let mut e = ed("3. 第三", "3. 第三".len());
        e.insert_newline();
        assert_eq!(e.text, "3. 第三\n4. ");
        let mut e = ed("  - 缩进", "  - 缩进".len());
        e.insert_newline();
        assert_eq!(e.text, "  - 缩进\n  - ");
    }

    #[test]
    fn indent_outdent_selection() {
        let mut e = ed("甲\n乙\n丙", 0);
        e.anchor = 0;
        e.head = e.text.len();
        e.indent();
        assert_eq!(e.text, "  甲\n  乙\n  丙");
        e.outdent();
        assert_eq!(e.text, "甲\n乙\n丙");
    }

    #[test]
    fn wrap_toggle_bold() {
        let mut e = ed("重要", 0);
        e.anchor = 0;
        e.head = e.text.len();
        e.wrap_selection("**");
        assert_eq!(e.text, "**重要**");
        assert_eq!(e.selected_text(), "重要");
        e.wrap_selection("**");
        assert_eq!(e.text, "重要");
    }

    #[test]
    fn ime_composition_commit_one_undo() {
        let mut e = ed("你好", "你好".len());
        e.set_marked(None, "shijie", None);
        assert_eq!(e.text, "你好shijie");
        assert!(e.is_composing());
        e.set_marked(None, "世界", None);
        assert_eq!(e.text, "你好世界");
        e.commit_text(None, "世界");
        assert!(!e.is_composing());
        assert_eq!(e.text, "你好世界");
        e.undo(); // whole composition is one step
        assert_eq!(e.text, "你好");
        e.redo();
        assert_eq!(e.text, "你好世界");
    }

    #[test]
    fn ime_cancel_and_unmark() {
        let mut e = ed("abc", 3);
        e.set_marked(None, "ni", None);
        e.cancel_marked();
        assert_eq!(e.text, "abc");
        assert_eq!(e.head, 3);
        e.undo(); // cancel left no undo step
        assert_eq!(e.text, "abc");

        e.set_marked(None, "你", None);
        e.unmark();
        assert_eq!(e.text, "abc你");
        e.undo();
        assert_eq!(e.text, "abc");
    }

    #[test]
    fn ime_marked_selection_inside() {
        let mut e = ed("", 0);
        e.set_marked(None, "nihao", Some(2..5));
        assert_eq!(e.selection(), 2..5);
        assert_eq!(e.marked, Some(0..5));
    }

    #[test]
    fn utf16_round_trip() {
        let e = ed("a中😀b", 0);
        assert_eq!(e.byte_to_utf16(1), 1);
        assert_eq!(e.byte_to_utf16(4), 2);
        assert_eq!(e.byte_to_utf16(8), 4);
        assert_eq!(e.utf16_to_byte(2), 4);
        assert_eq!(e.utf16_to_byte(4), 8);
        assert_eq!(e.text_for_utf16_range(1..4).unwrap(), "中😀");
    }

    #[test]
    fn live_preview_hides_markers_and_maps() {
        let line = "## 标题 **粗** 与 [[双链|别名]]";
        let d = display_line(line, true);
        assert_eq!(d.text, "标题 粗 与 别名");
        // Clicking display start maps past "## ".
        assert_eq!(d.display_to_source(0), 3);
        // Source offset of 粗 maps to its display offset.
        let src = line.find('粗').unwrap();
        let disp = d.source_to_display(src);
        assert_eq!(&d.text[disp..disp + 3], "粗");
        let src_mode = display_line(line, false);
        assert_eq!(src_mode.text, line);
    }

    #[test]
    fn select_word_and_line() {
        let mut e = ed("hello 世界\n第二行", 8);
        e.select_word_at(8);
        assert_eq!(e.selected_text(), "世界");
        e.select_line_at(8);
        assert_eq!(e.selected_text(), "hello 世界");
    }

    #[test]
    fn toggle_task_flips_adds_and_preserves_caret() {
        let mut e = ed("- [ ] 写代码", 6);
        e.toggle_task();
        assert_eq!(e.text, "- [x] 写代码");
        assert_eq!(e.head, 6);
        e.toggle_task();
        assert_eq!(e.text, "- [ ] 写代码");
        let mut e = ed("  - 普通列表", 4);
        e.toggle_task();
        assert_eq!(e.text, "  - [ ] 普通列表");
        assert_eq!(e.head, 8); // shifted past inserted "[ ] "
        let mut e = ed("普通段落", 0);
        e.toggle_task();
        assert_eq!(e.text, "- [ ] 普通段落");
        e.undo();
        assert_eq!(e.text, "普通段落");
    }

    #[test]
    fn home_toggles_indent() {
        let mut e = ed("    缩进文本", 10);
        e.move_line_start(false);
        assert_eq!(e.head, 4);
        e.move_line_start(false);
        assert_eq!(e.head, 0);
    }
    #[test]
    fn link_at_resolves_wiki_url_tag() {
        let line = "见 [[双链与图谱|别名]] 和 [[项目/计划#切片]] 与 [官网](https://example.com) #工作流 尾";
        let hit = link_at(line, line.find("别名").unwrap()).unwrap();
        assert_eq!(hit.target, InlineTarget::Wiki { target: "双链与图谱".into(), anchor: None });
        let hit = link_at(line, line.find("切片").unwrap()).unwrap();
        assert_eq!(hit.target, InlineTarget::Wiki { target: "项目/计划".into(), anchor: Some("切片".into()) });
        let hit = link_at(line, line.find("官网").unwrap()).unwrap();
        assert_eq!(hit.target, InlineTarget::Url { url: "https://example.com".into(), external: true });
        let hit = link_at(line, line.find("工作流").unwrap()).unwrap();
        assert_eq!(hit.target, InlineTarget::Tag { tag: "工作流".into() });
        assert!(link_at(line, 0).is_none());
        assert!(link_at("`[[不是链接]]`", 3).is_none());
        assert!(link_at("# 标题", 2).is_none());
        let bare = "看 https://a.b/c。";
        assert_eq!(
            link_at(bare, 8).unwrap().target,
            InlineTarget::Url { url: "https://a.b/c".into(), external: true }
        );
    }

    #[test]
    fn toggle_task_line_flips_only_task_lines() {
        let text = "# T\n\n- [ ] 甲\n- 普通\n  - [x] 乙\n";
        assert_eq!(toggle_task_line(text, 2).unwrap(), "# T\n\n- [x] 甲\n- 普通\n  - [x] 乙\n");
        assert_eq!(toggle_task_line(text, 4).unwrap(), "# T\n\n- [ ] 甲\n- 普通\n  - [ ] 乙\n");
        assert_eq!(toggle_task_line(text, 3), None);
        assert_eq!(toggle_task_line(text, 99), None);
        assert_eq!(task_checkbox_range("- [ ] x"), Some(2..5));
        assert_eq!(task_checkbox_range("- x"), None);
    }
}
