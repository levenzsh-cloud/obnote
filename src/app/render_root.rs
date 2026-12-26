//! AppView: render_root (split from main.rs, mechanical move).

use crate::*;

/// Parse a `plugin:<pluginId>:<viewId>` center tab id.

pub(crate) fn parse_plugin_tab(tab: &str) -> Option<(String, String)> {
    let rest = tab.strip_prefix("plugin:")?;
    let (plugin_id, view_id) = rest.split_once(':')?;
    Some((plugin_id.to_string(), view_id.to_string()))
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if rendering::perf_enabled() {
            static RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = RENDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            eprintln!("[perf] app_render #{n}");
        }
        if self.sync.activation_sub.is_none() {
            self.sync.activation_sub =
                Some(cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.close_transient_overlays();
                        cx.notify();
                    }
                }));
        }
        if !self.core.focus.is_focused(window) {
            window.focus(&self.core.focus, cx);
        }
        if self.shell.welcome {
            return self.render_welcome(cx);
        }
        let win = window.bounds().size;
        let win_w = f32::from(win.width);
        let win_h = f32::from(win.height);
        self.core.win_w = win_w;
        self.core.win_h = win_h;
        let ribbon_w = if self.core.settings.show_ribbon {
            44.
        } else {
            0.
        };
        let (left_w, right_w) = self.sidebar_widths(win_w, cx);
        let status_h = if self.core.settings.show_status_bar {
            26.
        } else {
            0.
        };
        // A sidebar dragged to max squeezes the center to nothing
        // (Obsidian); leaf/tab state is untouched, drag back to
        // restore. The center container clips at its real width.
        let center_rect = (
            ribbon_w + left_w,
            32.,
            (win_w - ribbon_w - left_w - right_w).max(0.),
            (win_h - status_h - 32.).max(0.),
        );
        let layout = self.space.layout.clone();
        div()
            .id("root")
            .relative()
            .track_focus(&self.core.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // Esc cancels an in-flight plugin drag before any
                // other Esc handling (menus, palette, …).
                if event.keystroke.key == "escape" && schema_drag::is_active() {
                    schema_drag::mark_cancelled();
                    cx.stop_active_drag(window);
                    cx.notify();
                    return;
                }
                // Esc likewise cancels a qdoc block drag.
                if event.keystroke.key == "escape" && this.qdoc_drag_active() {
                    this.qdoc_cancel_drag();
                    cx.stop_active_drag(window);
                    cx.notify();
                    return;
                }
                this.on_key(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    // Click-outside blur: any click that did not just
                    // focus an input releases the keyboard owner
                    // (committing inline edits). Modal inputs
                    // (palette/settings) manage their own layers.
                    if this.edit.active_input != ActiveInput::None
                        && this.edit.active_input != ActiveInput::Palette
                        && this.edit.active_input_at.elapsed() > Duration::from_millis(80)
                    {
                        // Editable commits on blur when changed
                        // (Enter commits, Esc cancels); other
                        // schema inputs just lose focus.
                        if this.plugins.plugin_input.mode == schema_ui::SchemaInputMode::Editable
                            && this.plugins.plugin_input.editor.text
                                != this.plugins.plugin_input.original
                        {
                            if let (Some(event), Some((pid, vid))) = (
                                this.plugins.plugin_input.focused_event.take(),
                                this.plugins.plugin_input_target.take(),
                            ) {
                                let value = this.plugins.plugin_input.editor.text.clone();
                                this.plugins.plugin_input.blur();
                                this.plugin_event(
                                    &pid,
                                    &vid,
                                    &event,
                                    serde_json::json!({"value": value}),
                                    cx,
                                );
                            }
                        }
                        this.clear_active_input();
                        cx.notify();
                    }
                    // Clicking outside the tree (editor etc.) hands
                    // arrow/Delete keys back to the editor. Tree row
                    // clicks re-focus in on_click, after this runs.
                    if this.sidebar.tree_focused
                        && this.sidebar.tree_focused_at.elapsed() > Duration::from_millis(80)
                    {
                        this.sidebar.tree_focused = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let x = f32::from(event.position.x);
                let y = f32::from(event.position.y);
                if this.tabs.tab_drag.is_some() && this.on_tab_drag_move(x, y) {
                    cx.notify();
                }
                if this.sidebar.tree_drag.is_some() {
                    let dock = (ribbon_w, ribbon_w + left_w);
                    if this.tree_drag_move(x, y, dock) {
                        cx.notify();
                    }
                }
                if this.edit.scrollbar_drag.is_some() && this.scrollbar_drag_move(y) {
                    cx.notify();
                }
                this.on_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.edit.editor_drag = None;
                    this.edit.scrollbar_drag = None;
                    this.tree_drag_end(cx);
                    this.on_tab_drag_end(cx);
                    this.on_drag_end(cx);
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(c(self.theme().bg_primary))
            .font(ui_font())
            .text_size(px(self.ui_fs()))
            .text_color(c(self.theme().text))
            .child(self.render_topbar(win_w, left_w, right_w, cx))
            .children(self.render_conflict_banner(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(self.core.settings.show_ribbon, |d| {
                        d.child(self.render_ribbon(cx))
                    })
                    .when(left_w > 0.5, |d| {
                        // Clip at the animated width; content keeps
                        // its final width (no reflow jitter).
                        d.child(
                            div()
                                .w(px(left_w))
                                .flex_none()
                                .overflow_hidden()
                                .flex()
                                .child(self.render_left(cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_node(&layout, center_rect, true, window, cx)),
                    )
                    .when(right_w > 0.5, |d| {
                        d.child(
                            div()
                                .w(px(right_w))
                                .flex_none()
                                .overflow_hidden()
                                .flex()
                                .justify_end()
                                .child(self.render_right(cx)),
                        )
                    }),
            )
            .when(self.core.settings.show_status_bar, |d| {
                d.child(self.render_status_bar(cx))
            })
            // Full-height sidebar dividers: over topbar, middle row
            // and status bar alike (below menus/modals).
            .when(left_w > 0.5, |d| {
                d.child(self.render_resize_handle(true, ribbon_w + left_w, cx))
            })
            .when(right_w > 0.5, |d| {
                d.child(self.render_resize_handle(false, win_w - right_w, cx))
            })
            .children(self.render_toast(cx))
            .children(self.render_vault_switcher(win_w, win_h, cx))
            .children(self.render_menus(win_w, win_h, cx))
            .children(self.render_qbase_field_editor(win_w, win_h, cx))
            .children(self.render_qbase_note_picker(win_w, win_h, cx))
            .children(self.render_qbase_attach_editor(win_w, win_h, cx))
            .children(self.render_qbase_csv_import(win_w, win_h, cx))
            .children(self.render_plugin_popover(win_w, win_h, cx))
            .children(self.render_relation_editor(win_w, win_h, cx))
            .when(self.overlays.demo_tooltip, |d| {
                // OBNOTE_DEMO=tooltip: forced tooltip bubble next to
                // the ribbon command-palette button (screenshot).
                let t = self.theme();
                d.child(
                    div()
                        .absolute()
                        .left(px(54.))
                        .top(px(74.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_md()
                        .text_size(px(12.))
                        .text_color(c(t.text))
                        .child(format!("命令面板{}", self.hotkey_suffix("palette"))),
                )
            })
            .children(self.render_confirm(cx))
            .children(self.render_tab_drag_ghost())
            .children(self.render_tree_drag_ghost())
            .children(self.render_snippet_popup(cx))
            .when(self.overlays.palette_open, |d| {
                d.child(self.render_palette(cx))
            })
            .when(self.prefs.settings_open, |d| {
                d.child(self.render_settings(win_w, win_h, cx))
            })
            .children(self.render_approval_modal(cx))
            .children(self.render_market_overlay(win_w, win_h, cx))
            .children(self.render_install_confirm(cx))
            .children(self.render_csv_dialog(win_w, win_h, cx))
            .when(self.plugins.plugin_input.is_focused(), |d| {
                let focus = self.core.focus.clone();
                let entity = cx.entity();
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                let paths: Vec<PathBuf> = paths.paths().to_vec();
                this.handle_dropped_files(&paths);
                cx.notify();
            }))
    }
}
