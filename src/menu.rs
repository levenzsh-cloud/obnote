//! Generic context-menu model (Obsidian-shaped): items with optional
//! shortcut hint, checked state, danger styling, disabled state and
//! one level of submenu. Rendering lives in main.rs (theme + actions);
//! placement and keyboard navigation are pure functions here so they
//! can be unit-tested without a window.

#[derive(Debug, Clone, PartialEq)]
pub struct MenuItem {
    /// Stable id the host maps to an action.
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    /// Lucide-style icon name rendered in the icon column (Obsidian
    /// menus carry an icon per item); None keeps the column empty.
    pub icon: Option<String>,
    pub checked: bool,
    pub disabled: bool,
    pub danger: bool,
    pub separator_before: bool,
    pub submenu: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: &str, label: &str) -> Self {
        MenuItem {
            id: id.to_string(),
            label: label.to_string(),
            shortcut: None,
            icon: None,
            checked: false,
            disabled: false,
            danger: false,
            separator_before: false,
            submenu: Vec::new(),
        }
    }
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = Some(name.to_string());
        self
    }
    pub fn shortcut(mut self, s: &str) -> Self {
        self.shortcut = Some(s.to_string());
        self
    }
    pub fn checked(mut self, v: bool) -> Self {
        self.checked = v;
        self
    }
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
    pub fn disabled_if(mut self, v: bool) -> Self {
        self.disabled = v;
        self
    }
    pub fn danger_if(mut self, v: bool) -> Self {
        self.danger = v;
        self
    }
    pub fn sep_if(mut self, v: bool) -> Self {
        self.separator_before = v;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn sep(mut self) -> Self {
        self.separator_before = true;
        self
    }
    pub fn submenu(mut self, items: Vec<MenuItem>) -> Self {
        self.submenu = items;
        self
    }
    pub fn is_actionable(&self) -> bool {
        !self.disabled && self.submenu.is_empty()
    }
}

/// Estimated menu height: 30px rows (Obsidian density), 9px per
/// separator, 12px vertical padding.
pub fn menu_height(items: &[MenuItem]) -> f32 {
    let mut h = 12.;
    for item in items {
        if item.separator_before {
            h += 9.;
        }
        h += 30.;
    }
    h
}

/// Y offset of item `idx`'s top edge inside the menu panel:
/// 6px panel padding + 30px rows + 9px separators — the same
/// numbers render_menus lays out with, so a submenu aligned to
/// `menu_y + item_offset_y(..) - 6` never drifts from its parent
/// row however deep in the menu it sits (audit P2 drift).
pub fn item_offset_y(items: &[MenuItem], idx: usize) -> f32 {
    let mut y = 6.;
    for (i, item) in items.iter().enumerate() {
        if item.separator_before {
            y += 9.;
        }
        if i == idx {
            break;
        }
        y += 30.;
    }
    y
}

/// Place a menu of `w`×`h` anchored at (ax, ay) inside a `win_w`×`win_h`
/// window: prefer below-right of the anchor, flip left/up when it would
/// overflow, then clamp inside an 8px margin.
pub fn place_menu(ax: f32, ay: f32, w: f32, h: f32, win_w: f32, win_h: f32) -> (f32, f32) {
    let mut x = ax;
    if x + w > win_w - 8. {
        x = ax - w;
    }
    let mut y = ay;
    if y + h > win_h - 8. {
        y = ay - h;
    }
    x = x.clamp(8., (win_w - w - 8.).max(8.));
    y = y.clamp(8., (win_h - h - 8.).max(8.));
    (x, y)
}

/// Submenu placement: to the right of the parent menu, flipped to the
/// left when it would overflow the window.
pub fn place_submenu(
    parent_x: f32,
    parent_w: f32,
    item_y: f32,
    w: f32,
    h: f32,
    win_w: f32,
    win_h: f32,
) -> (f32, f32) {
    let mut x = parent_x + parent_w - 4.;
    if x + w > win_w - 8. {
        x = parent_x - w + 4.;
    }
    let y = item_y.clamp(8., (win_h - h - 8.).max(8.));
    (x.max(8.), y)
}

/// Move keyboard selection by `delta`, skipping disabled items and
/// wrapping around. Returns the new index (or the old one when nothing
/// is selectable).
pub fn move_selection(items: &[MenuItem], current: Option<usize>, delta: i32) -> Option<usize> {
    let selectable: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| !i.disabled)
        .map(|(i, _)| i)
        .collect();
    if selectable.is_empty() {
        return None;
    }
    let pos = current
        .and_then(|c| selectable.iter().position(|&i| i == c))
        .unwrap_or(if delta >= 0 { usize::MAX } else { 0 });
    let next = if pos == usize::MAX {
        0
    } else {
        (pos as i32 + delta).rem_euclid(selectable.len() as i32) as usize
    };
    Some(selectable[next])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<MenuItem> {
        vec![
            MenuItem::new("a", "关闭"),
            MenuItem::new("b", "导出为 PDF").disabled(),
            MenuItem::new("c", "删除").danger().sep(),
        ]
    }

    #[test]
    fn placement_flips_at_window_edges() {
        // Fits below-right.
        assert_eq!(
            place_menu(100., 100., 240., 300., 1440., 900.),
            (100., 100.)
        );
        // Right edge: flips left of the anchor.
        assert_eq!(
            place_menu(1400., 100., 240., 300., 1440., 900.),
            (1160., 100.)
        );
        // Bottom edge: flips above the anchor.
        assert_eq!(
            place_menu(100., 850., 240., 300., 1440., 900.),
            (100., 550.)
        );
        // Corner: both flips, still inside.
        let (x, y) = place_menu(1430., 890., 240., 300., 1440., 900.);
        assert!(x + 240. <= 1440. && y + 300. <= 900.);
        // Menu taller than window clamps to top margin.
        assert_eq!(place_menu(100., 100., 240., 1200., 1440., 900.).1, 8.);
    }

    #[test]
    fn submenu_flips_left_when_needed() {
        assert_eq!(
            place_submenu(100., 240., 200., 200., 150., 1440., 900.).0,
            336.
        );
        assert_eq!(
            place_submenu(1150., 240., 200., 200., 150., 1440., 900.).0,
            954.
        );
    }

    #[test]
    fn keyboard_selection_skips_disabled_and_wraps() {
        let items = items();
        assert_eq!(move_selection(&items, None, 1), Some(0));
        assert_eq!(move_selection(&items, Some(0), 1), Some(2)); // skips disabled
        assert_eq!(move_selection(&items, Some(2), 1), Some(0)); // wraps
        assert_eq!(move_selection(&items, Some(0), -1), Some(2));
        let none = vec![MenuItem::new("x", "x").disabled()];
        assert_eq!(move_selection(&none, None, 1), None);
    }

    #[test]
    fn item_offset_y_matches_row_layout() {
        // items(): a, b(disabled), c(sep before)
        assert_eq!(item_offset_y(&items(), 0), 6.);
        assert_eq!(item_offset_y(&items(), 1), 36.);
        assert_eq!(item_offset_y(&items(), 2), 6. + 30. + 30. + 9.);
        // Deep menu: 19th row must not drift (28px-row bug was ~36px).
        let deep: Vec<MenuItem> = (0..24)
            .map(|i| MenuItem::new(&format!("i{i}"), "x"))
            .collect();
        assert_eq!(item_offset_y(&deep, 18), 6. + 18. * 30.);
        assert_eq!(menu_height(&deep), item_offset_y(&deep, 23) + 30. + 6.);
    }

    #[test]
    fn height_counts_separators() {
        assert_eq!(menu_height(&items()), 12. + 30. * 3. + 9.);
    }
}
