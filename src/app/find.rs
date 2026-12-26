//! AppView: find (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Jump to find match `dir` (+1/-1) in the find leaf's editor.
    pub(crate) fn find_jump(&mut self, dir: i32) {
        let Some(find) = &self.edit.find else { return };
        let (leaf, query, current) = (find.leaf, find.query.clone(), find.current);
        let Some(rel) = self
            .space
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        let _ = query;
        self.ensure_editor(leaf, &rel);
        let matches = {
            let text = self
                .edit
                .editors
                .get(&(leaf, rel.clone()))
                .map(|ed| ed.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
                .unwrap_or_default()
        };
        if matches.is_empty() {
            return;
        }
        let next = (current as i32 + dir).rem_euclid(matches.len() as i32) as usize;
        if let Some(find) = &mut self.edit.find {
            find.current = next;
        }
        let range = matches[next].range.clone();
        self.unfold_to_offset(&rel, range.start);
        if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel)) {
            ed.anchor = range.start;
            ed.head = range.end;
        }
        self.edit.caret_follow.insert(leaf);
        self.reset_blink();
    }

    // ---- folding (L2) ---------------------------------------------------

    pub(crate) fn save_folds(&self) {
        let map: std::collections::BTreeMap<&String, Vec<usize>> = self
            .edit
            .folds
            .iter()
            .filter(|(_, set)| !set.is_empty())
            .map(|(rel, set)| {
                let mut lines: Vec<usize> = set.iter().copied().collect();
                lines.sort_unstable();
                (rel, lines)
            })
            .collect();
        if let Ok(json) = serde_json::to_string_pretty(&map) {
            let _ =
                vaultfs::atomic_write(&self.core.index.root, ".obnote/folds.json", json.as_bytes());
        }
    }

    /// Toggle the fold at header `line` of `rel`. When folding hides
    /// the caret, the caret moves to the end of the header line.
    pub(crate) fn toggle_fold(&mut self, rel: &str, line: usize) {
        if self
            .edit
            .reading_sel
            .as_ref()
            .map(|sel| sel.rel == rel)
            .unwrap_or(false)
        {
            self.edit.reading_sel = None;
        }
        let set = self.edit.folds.entry(rel.to_string()).or_default();
        let now_folded = if set.contains(&line) {
            set.remove(&line);
            false
        } else {
            set.insert(line);
            true
        };
        if now_folded {
            // Move any caret that just got hidden to the header end.
            let keys: Vec<(u64, String)> = self
                .edit
                .editors
                .keys()
                .filter(|(_, r)| r == rel)
                .cloned()
                .collect();
            for key in keys {
                let folded = self.edit.folds.get(rel).cloned().unwrap_or_default();
                let hidden = match self.edit.editors.get(&key) {
                    Some(ed) => fold::hidden_lines(&ed.text, &folded),
                    None => continue,
                };
                if let Some(ed) = self.edit.editors.get_mut(&key) {
                    let head_line = ed.text[..ed.head.min(ed.text.len())].matches('\n').count();
                    if hidden.contains(&head_line) {
                        let header_end = ed
                            .text
                            .split('\n')
                            .take(line + 1)
                            .map(|l| l.len() + 1)
                            .sum::<usize>()
                            .saturating_sub(1);
                        ed.set_caret(header_end, false);
                    }
                }
            }
        }
        self.save_folds();
    }

    /// Unfold whatever hides byte `offset` in `rel` (find jump /
    /// outline jump / search hit), so the target is visible.
    pub(crate) fn unfold_to_offset(&mut self, rel: &str, offset: usize) {
        let Some(set) = self.edit.folds.get(rel).cloned() else {
            return;
        };
        if set.is_empty() {
            return;
        }
        let hiding = {
            let text = self
                .edit
                .editors
                .iter()
                .find(|((_, r), _)| r == rel)
                .map(|(_, e)| e.text.as_str())
                .or_else(|| self.core.index.note(rel).and_then(|n| n.content.as_deref()))
                .unwrap_or_default();
            let line = text[..offset.min(text.len())].matches('\n').count();
            fold::folds_hiding(text, &set, line)
        };
        if !hiding.is_empty() {
            if let Some(set) = self.edit.folds.get_mut(rel) {
                for h in hiding {
                    set.remove(&h);
                }
            }
            self.save_folds();
        }
    }

    // ---- find & replace (L2) --------------------------------------------

    /// Cached matches for the find bar / editor highlights.
    pub(crate) fn find_matches_cached(
        &self,
        leaf: u64,
        rel: &str,
        text: &str,
    ) -> Result<Vec<find_replace::Match>, String> {
        let Some(find) = &self.edit.find else {
            return Ok(Vec::new());
        };
        if find.query.is_empty() {
            return Ok(Vec::new());
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hasher::write(&mut hasher, text.as_bytes());
        std::hash::Hasher::write(&mut hasher, find.replacement.as_bytes());
        let hash = std::hash::Hasher::finish(&hasher);
        {
            let cache = self.edit.find_cache.borrow();
            if let Some((l, r, q, cs, rx, h, result)) = &*cache {
                if *l == leaf
                    && r == rel
                    && q == &find.query
                    && *cs == find.case_sensitive
                    && *rx == find.use_regex
                    && *h == hash
                {
                    return result.clone();
                }
            }
        }
        let result = find_replace::find_all(text, &find.query, &find.replacement, find.options());
        *self.edit.find_cache.borrow_mut() = Some((
            leaf,
            rel.to_string(),
            find.query.clone(),
            find.case_sensitive,
            find.use_regex,
            hash,
            result.clone(),
        ));
        result
    }

    /// Open the find bar (replace row when `replace`), focusing the
    /// find field, or the replace field when a query already exists.
    pub(crate) fn open_find(&mut self, leaf: u64, replace: bool) {
        match &mut self.edit.find {
            Some(find) if find.leaf == leaf => {
                find.focused = true;
                if replace {
                    find.replace_open = true;
                    find.focus_replace = !find.query.is_empty();
                } else {
                    find.focus_replace = false;
                }
            }
            _ => {
                self.edit.find = Some(FindState {
                    leaf,
                    query: String::new(),
                    current: 0,
                    focused: true,
                    replacement: String::new(),
                    replace_open: replace,
                    focus_replace: false,
                    case_sensitive: false,
                    use_regex: false,
                    message: None,
                });
            }
        }
        self.set_active_input(ActiveInput::Find);
    }

    /// Replace the current match and advance to the next one.
    pub(crate) fn replace_current(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.edit.find else { return };
        let (leaf, current) = (find.leaf, find.current);
        let Some(rel) = self
            .space
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        if self.mode_of(leaf) == EditorMode::Reading {
            self.set_mode(leaf, EditorMode::LivePreview);
        }
        self.set_focus(leaf);
        self.ensure_editor(leaf, &rel);
        let matches = match {
            let text = self
                .edit
                .editors
                .get(&(leaf, rel.clone()))
                .map(|e| e.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
        } {
            Ok(m) => m,
            Err(e) => {
                if let Some(find) = &mut self.edit.find {
                    find.message = Some(e);
                }
                return;
            }
        };
        if matches.is_empty() {
            if let Some(find) = &mut self.edit.find {
                find.message = Some("无匹配，未替换".to_string());
            }
            return;
        }
        let idx = current.min(matches.len() - 1);
        let m = matches[idx].clone();
        self.unfold_to_offset(&rel, m.range.start);
        if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel.clone())) {
            ed.replace_range_undo(m.range, &m.replacement);
        }
        if let Some(find) = &mut self.edit.find {
            // The next match slides into this index.
            find.current = idx;
            find.message = None;
        }
        self.after_edit(cx);
        self.find_jump(0);
    }

    /// Replace every match as one undo step.
    pub(crate) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.edit.find else { return };
        let leaf = find.leaf;
        let Some(rel) = self
            .space
            .layout
            .leaf(leaf)
            .and_then(|l| l.active_tab().map(|s| s.to_string()))
        else {
            return;
        };
        if self.mode_of(leaf) == EditorMode::Reading {
            self.set_mode(leaf, EditorMode::LivePreview);
        }
        self.set_focus(leaf);
        self.ensure_editor(leaf, &rel);
        let matches = match {
            let text = self
                .edit
                .editors
                .get(&(leaf, rel.clone()))
                .map(|e| e.text.as_str())
                .unwrap_or_default();
            self.find_matches_cached(leaf, &rel, text)
        } {
            Ok(m) => m,
            Err(e) => {
                if let Some(find) = &mut self.edit.find {
                    find.message = Some(e);
                }
                return;
            }
        };
        if matches.is_empty() {
            if let Some(find) = &mut self.edit.find {
                find.message = Some("无匹配，未替换".to_string());
            }
            return;
        }
        let pairs: Vec<(Range<usize>, String)> = matches
            .into_iter()
            .map(|m| (m.range, m.replacement))
            .collect();
        let count = self
            .edit
            .editors
            .get_mut(&(leaf, rel.clone()))
            .map(|ed| ed.replace_all_undo(pairs))
            .unwrap_or(0);
        if let Some(find) = &mut self.edit.find {
            find.current = 0;
            find.message = Some(format!("已替换 {count} 处（一次撤销可还原）"));
        }
        self.edit.caret_follow.insert(leaf);
        self.after_edit(cx);
    }

    // ---- overlay scrollbar (L2) ------------------------------------------
    //
    // Thin translucent thumb on a 12px hover track at the right edge
    // of a scroll container. The caller wraps the container in a
    // `relative` div with `.group(group_name)`; the thumb shows on
    // group hover or while dragging. Drag the thumb to scroll, click
    // the track to page. Geometry lives in `scrollbar.rs`.

    pub(crate) fn render_scrollbar(
        &self,
        id: &str,
        group: &str,
        handle: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bounds = handle.bounds();
        let viewport_h = f32::from(bounds.size.height);
        let max_scroll = f32::from(handle.max_offset().y);
        let scroll_top = -f32::from(handle.offset().y);
        let content_h = viewport_h + max_scroll;
        let thumb = scrollbar::thumb_geometry(viewport_h, content_h, scroll_top, viewport_h)?;
        let t = self.theme();
        let dragging = self
            .edit
            .scrollbar_drag
            .as_ref()
            .map(|d| d.id == id)
            .unwrap_or(false);
        let handle_down = handle.clone();
        let id_owned = id.to_string();
        Some(
            div()
                .id(SharedString::from(format!("scrollbar-{id}")))
                .absolute()
                .right(px(0.))
                .top(px(0.))
                .bottom(px(0.))
                .w(px(12.))
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let bounds = handle_down.bounds();
                        let viewport_h = f32::from(bounds.size.height);
                        let content_h = viewport_h + f32::from(handle_down.max_offset().y);
                        let scroll_top = -f32::from(handle_down.offset().y);
                        let click_y = f32::from(event.position.y) - f32::from(bounds.origin.y);
                        match scrollbar::page_scroll_top(
                            viewport_h, content_h, scroll_top, viewport_h, click_y,
                        ) {
                            Some(target) => {
                                handle_down.set_offset(point(px(0.), px(-target)));
                            }
                            None => {
                                if let Some(thumb) = scrollbar::thumb_geometry(
                                    viewport_h, content_h, scroll_top, viewport_h,
                                ) {
                                    this.edit.scrollbar_drag = Some(ScrollbarDrag {
                                        id: id_owned.clone(),
                                        handle: handle_down.clone(),
                                        grab_dy: click_y - thumb.y,
                                    });
                                }
                            }
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .top(px(thumb.y))
                        .w(px(6.))
                        .h(px(thumb.height))
                        .rounded_full()
                        .bg(rgb(t.text_faint).opacity(if dragging { 0.55 } else { 0.35 }))
                        .opacity(if dragging { 1. } else { 0. })
                        .group_hover(group.to_string(), |s| s.opacity(1.)),
                )
                .into_any_element(),
        )
    }

    /// Wrap a scroll container with its overlay scrollbar.
    pub(crate) fn scroll_wrap(
        &self,
        id: &str,
        handle: &ScrollHandle,
        el: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = format!("{id}-scroll-group");
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .group(group.clone())
            .child(el)
            .children(self.render_scrollbar(id, &group, handle, cx))
            .into_any_element()
    }

    /// Fold arrow for reading mode (hover reveals, folded stays).
    pub(crate) fn fold_arrow(
        &self,
        rel: &str,
        line: usize,
        folded: bool,
        left: f32,
        top: f32,
        group: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let rel = rel.to_string();
        div()
            .id(SharedString::from(format!("fold-arrow-reading-{line}")))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(18.))
            .h(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .hover(|s| s.bg(c(t.bg_hover)))
            .opacity(if folded || self.edit.demo_fold_arrows {
                1.
            } else {
                0.
            })
            .group_hover(group.to_string(), |s| s.opacity(1.))
            .child(icon(
                if folded {
                    "chevron-right"
                } else {
                    "chevron-down"
                },
                14.,
                c(t.text_faint),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_fold(&rel, line);
                    cx.notify();
                }),
            )
    }

    /// Root mouse-move hook for scrollbar dragging.
    pub(crate) fn scrollbar_drag_move(&mut self, y: f32) -> bool {
        let Some(drag) = &self.edit.scrollbar_drag else {
            return false;
        };
        let bounds = drag.handle.bounds();
        let viewport_h = f32::from(bounds.size.height);
        let content_h = viewport_h + f32::from(drag.handle.max_offset().y);
        let thumb_y = y - f32::from(bounds.origin.y) - drag.grab_dy;
        let target = scrollbar::scroll_top_for_thumb_y(viewport_h, content_h, thumb_y, viewport_h);
        drag.handle.set_offset(point(px(0.), px(-target)));
        true
    }
}
