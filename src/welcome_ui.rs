//! P6 first-run launcher (welcome screen) + update-check wiring.
//!
//! The launcher shows when the app starts without a vault argument
//! and no recent vault exists (or with `OBNOTE_DEMO=welcome`).
//! Choosing a vault spawns a fresh process for it and quits this
//! one — the same model Obsidian's vault switcher uses, and it
//! keeps every per-vault subsystem (index, watcher, plugins, trust)
//! on the single well-tested startup path.

use std::path::PathBuf;
use std::sync::mpsc::channel;

use gpui::prelude::*;
use gpui::{div, px, Context, Div, FontWeight, KeyDownEvent, SharedString};

use crate::icons::icon;
use crate::release::{self, UpdateStatus};
use crate::{c, AppView, TextField};

impl AppView {
    /// Spawn a new ObNote process for `path` and quit this one.
    pub fn open_vault_in_new_process(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.is_dir() {
            self.welcome_error = Some(format!("文件夹不存在：{}", path.display()));
            cx.notify();
            return;
        }
        release::remember_vault(&path);
        match std::env::current_exe() {
            Ok(exe) => match std::process::Command::new(&exe).arg(&path).spawn() {
                Ok(_) => cx.quit(),
                Err(e) => {
                    self.welcome_error = Some(format!("启动失败：{e}"));
                    cx.notify();
                }
            },
            Err(e) => {
                self.welcome_error = Some(format!("无法定位自身可执行文件：{e}"));
                cx.notify();
            }
        }
    }

    pub fn welcome_create(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.welcome_new_path.trim());
        if path.as_os_str().is_empty() {
            self.welcome_error = Some("先填写新 Vault 的路径".into());
            cx.notify();
            return;
        }
        match release::create_vault(&path) {
            Ok(created) => self.open_vault_in_new_process(created, cx),
            Err(e) => {
                self.welcome_error = Some(e);
                cx.notify();
            }
        }
    }

    pub fn welcome_open_existing(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.welcome_open_path.trim());
        if path.as_os_str().is_empty() {
            self.welcome_error = Some("先填写或选择已有文件夹路径".into());
            cx.notify();
            return;
        }
        self.open_vault_in_new_process(path, cx);
    }

    pub fn welcome_browse(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 Vault 文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.first().cloned() {
                    let _ = this.update(cx, |this, cx| {
                        this.welcome_open_path = path.to_string_lossy().into_owned();
                        this.open_vault_in_new_process(path, cx);
                    });
                }
            }
        })
        .detach();
    }

    // ---------------------------------------------------------------
    // Update check (About page): query only, never auto-install.
    // ---------------------------------------------------------------

    pub fn start_update_check(&mut self) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_status = Some("正在检查更新…".into());
        let (tx, rx) = channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(release::check_for_update());
        });
    }

    pub fn update_poll(&mut self) -> bool {
        let result = match &self.update_rx {
            Some(rx) => match rx.try_recv() {
                Ok(result) => Some(result),
                Err(_) => None,
            },
            None => None,
        };
        let Some(result) = result else { return false };
        self.update_rx = None;
        self.update_checking = false;
        self.update_status = Some(match result {
            Ok(UpdateStatus::UpToDate { latest }) => {
                format!("已是最新版本（当前 {}，最新 {latest}）", release::VERSION)
            }
            Ok(UpdateStatus::Available(info)) => format!(
                "有新版本 {}（{}）：{}（ObNote 不自动下载安装，请手动更新）",
                info.tag, info.published_at, info.html_url
            ),
            Err(e) => e,
        });
        true
    }

    // ---------------------------------------------------------------
    // Launcher rendering
    // ---------------------------------------------------------------

    fn welcome_input(
        &self,
        field: TextField,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        let editing = self.editing_field == Some(field);
        div()
            .id(SharedString::from(format!("welcome-field-{field:?}")))
            .flex_1()
            .min_w(px(0.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(if editing { t.accent } else { t.border }))
            .text_size(px(self.ui_fs()))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .child(if value.is_empty() {
                placeholder.to_string()
            } else if editing {
                format!("{value}▌")
            } else {
                value.to_string()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.editing_field = Some(field);
                cx.notify();
            }))
    }

    fn welcome_action_row(
        &self,
        id: &str,
        icon_name: &str,
        title: &str,
        desc: &str,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id.to_string()))
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .py(px(13.))
            .rounded(px(12.))
            .bg(c(t.bg_secondary))
            .border_1()
            .border_color(c(t.border))
            .hover(|s| s.border_color(c(t.accent)).bg(c(t.bg_hover)))
            .child(
                div()
                    .size(px(38.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(c(t.accent_deep))
                    .child(icon(icon_name, 19., c(0xffffff))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child(desc.to_string()),
                    ),
            )
            .child(icon("chevron-right", 16., c(t.text_faint)))
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }

    pub fn render_welcome(&mut self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let t = self.theme();
        let recents = release::recent_vaults();
        let sample = release::sample_vault_path();

        // Left brand panel: deep-purple block echoing the app icon.
        let brand = div()
            .w(px(320.))
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(36.))
            .rounded_tl(px(18.))
            .rounded_bl(px(18.))
            .bg(c(0x45259e))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(22.))
                    .child(
                        // Icon mark drawn with divs: squircle + page.
                        div()
                            .size(px(84.))
                            .rounded(px(20.))
                            .bg(c(0x6a44d6))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(38.))
                                    .h(px(50.))
                                    .rounded(px(5.))
                                    .bg(c(0xffffff))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.))
                                    .p(px(7.))
                                    .child(div().h(px(5.)).w(px(18.)).rounded_full().bg(c(0x6a44d6)))
                                    .child(div().h(px(4.)).rounded_full().bg(c(0xc9bdf2)))
                                    .child(div().h(px(4.)).w(px(16.)).rounded_full().bg(c(0xc9bdf2))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(34.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(0xffffff))
                                    .child("ObNote"),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(21.))
                                    .text_color(c(0xd9ccff))
                                    .child("本地优先、AI 原生的笔记与资料工作台。笔记是纯 Markdown 文件，Vault 就是一个文件夹。"),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(0xb79cff))
                    .child(format!("版本 {} · 纯 Rust + GPUI", release::VERSION)),
            );

        let mut actions = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(32.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(t.text))
                            .child("打开一个 Vault"),
                    )
                    .child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(t.text_muted))
                            .child("新建、打开已有文件夹，或先逛逛示例 Vault。"),
                    ),
            );

        if !recents.is_empty() {
            let mut list = div().flex().flex_col().gap(px(6.)).child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text_muted))
                    .child("最近打开"),
            );
            for (i, path) in recents.iter().take(4).enumerate() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let full = path.display().to_string();
                let target = path.clone();
                list = list.child(self.welcome_action_row(
                    &format!("welcome-recent-{i}"),
                    "vault",
                    &name,
                    &full,
                    cx,
                    move |this, cx| this.open_vault_in_new_process(target.clone(), cx),
                ));
            }
            actions = actions.child(list);
        }

        actions = actions
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_muted))
                            .child("新建 Vault（含示例笔记）"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.welcome_input(
                                TextField::WelcomeNewPath,
                                &self.welcome_new_path.clone(),
                                "/path/to/new-vault",
                                cx,
                            ))
                            .child(self.small_button(
                                "welcome-create".into(),
                                "创建并打开",
                                true,
                                cx,
                                |this, cx| this.welcome_create(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_muted))
                            .child("打开已有文件夹"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.welcome_input(
                                TextField::WelcomeOpenPath,
                                &self.welcome_open_path.clone(),
                                "/path/to/vault",
                                cx,
                            ))
                            .child(self.small_button(
                                "welcome-browse".into(),
                                "浏览…",
                                false,
                                cx,
                                |this, cx| this.welcome_browse(cx),
                            ))
                            .child(self.small_button(
                                "welcome-open".into(),
                                "打开",
                                false,
                                cx,
                                |this, cx| this.welcome_open_existing(cx),
                            )),
                    ),
            );

        if let Some(sample_path) = sample {
            actions = actions.child(self.welcome_action_row(
                "welcome-sample",
                "vault",
                "打开示例 Vault",
                "10 篇中文示例笔记：双链、属性、项目数据库、插件与 AI 演示。",
                cx,
                move |this, cx| this.open_vault_in_new_process(sample_path.clone(), cx),
            ));
        }

        if let Some(error) = &self.welcome_error {
            actions = actions.child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(c(0x4a2430))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(0xffb4c0))
                    .child(error.clone()),
            );
        }

        div()
            .id("welcome-root")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(c(t.bg_primary))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_key(event, cx);
            }))
            .child(
                div()
                    .w(px(920.))
                    .h(px(600.))
                    .flex()
                    .rounded(px(18.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c(t.border))
                    .bg(c(t.modal_bg))
                    .child(brand)
                    .child(actions),
            )
    }

    // ---------------------------------------------------------------
    // Vault switcher (bottom-left vault name, Obsidian-style) +
    // bottom-right toast notices.
    // ---------------------------------------------------------------

    /// Switch this window to another vault in place: flush dirty
    /// notes, persist workspace/settings, then rebuild AppView state
    /// for the new root (index, watcher, plugin trust, layout are
    /// all per-vault and reload from the new folder). Poll/blink
    /// loops are entity-level and keep running (see AppView::new).
    pub fn switch_vault(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.is_dir() {
            self.vault_switch_error = Some(format!("文件夹不存在：{}", path.display()));
            cx.notify();
            return;
        }
        let canonical =
            std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let current = std::fs::canonicalize(&self.index.root)
            .unwrap_or_else(|_| self.index.root.clone());
        if canonical == current {
            self.vault_switcher_open = false;
            cx.notify();
            return;
        }
        self.save_all_dirty();
        self.persist_workspace();
        self.persist_settings();
        release::remember_vault(&canonical);
        std::env::remove_var("OBNOTE_WELCOME");
        let index = crate::index::VaultIndex::scan_paths(&canonical);
        let focus = self.focus.clone();
        let mut next = AppView::new(index, cx);
        next.focus = focus;
        next.welcome = false;
        next.status_msg = format!("已切换到 Vault「{}」", next.index.name);
        *self = next;
        cx.notify();
    }

    pub fn vault_switcher_browse(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 Vault 文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.first().cloned() {
                    let _ = this.update(cx, |this, cx| {
                        this.switch_vault(path, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub fn vault_switcher_open_path(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.vault_open_path.trim());
        if path.as_os_str().is_empty() {
            self.vault_switch_error = Some("先填写已有文件夹路径".into());
            cx.notify();
            return;
        }
        self.switch_vault(path, cx);
    }

    pub fn vault_switcher_create(&mut self, cx: &mut Context<Self>) {
        let name = self.vault_new_name.trim().to_string();
        if name.is_empty() || name.contains('/') || name.contains('\\') {
            self.vault_switch_error = Some("先填写新 Vault 名称（不能含路径分隔符）".into());
            cx.notify();
            return;
        }
        let parent = PathBuf::from(self.vault_new_parent.trim());
        if parent.as_os_str().is_empty() {
            self.vault_switch_error = Some("先填写存放位置".into());
            cx.notify();
            return;
        }
        match release::create_vault(&parent.join(&name)) {
            Ok(created) => self.switch_vault(created, cx),
            Err(e) => {
                self.vault_switch_error = Some(e);
                cx.notify();
            }
        }
    }

    fn switcher_row(
        &self,
        id: String,
        icon_name: &str,
        title: String,
        desc: String,
        trailing: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(icon(icon_name, 16., c(t.text_muted)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .overflow_hidden()
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(t.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(desc),
                    ),
            )
            .children(trailing)
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
                cx.notify();
            }))
    }

    /// Popover anchored above the bottom-left vault footer: recent
    /// vaults (current checked, others removable), open folder,
    /// create new. Scrim click / Esc closes.
    pub fn render_vault_switcher(
        &self,
        _win_w: f32,
        _win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.vault_switcher_open {
            return None;
        }
        let t = self.theme();
        let current = std::fs::canonicalize(&self.index.root)
            .unwrap_or_else(|_| self.index.root.clone());
        let mut panel = crate::overlay_panel(cx)
            .absolute()
            .left(px(52.))
            .bottom(px(76.))
            .w(px(360.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(8.))
            .rounded(px(12.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .child(
                div()
                    .px(px(12.))
                    .pt(px(6.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text_faint))
                    .child("切换 Vault"),
            );
        match self.vault_switcher_mode {
            "new" => {
                panel = panel
                    .child(
                        div()
                            .px(px(12.))
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child("名称"),
                    )
                    .child(
                        div().px(px(12.)).child(self.welcome_input(
                            TextField::VaultNewName,
                            &self.vault_new_name.clone(),
                            "我的 Vault",
                            cx,
                        )),
                    )
                    .child(
                        div()
                            .px(px(12.))
                            .pt(px(6.))
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child("存放位置"),
                    )
                    .child(
                        div().px(px(12.)).child(self.welcome_input(
                            TextField::VaultNewParent,
                            &self.vault_new_parent.clone(),
                            "/path/to/parent",
                            cx,
                        )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .px(px(12.))
                            .pt(px(10.))
                            .pb(px(6.))
                            .child(self.small_button(
                                "vault-new-create".into(),
                                "创建并打开",
                                true,
                                cx,
                                |this, cx| this.vault_switcher_create(cx),
                            ))
                            .child(self.small_button(
                                "vault-new-back".into(),
                                "返回",
                                false,
                                cx,
                                |this, _| {
                                    this.vault_switcher_mode = "list";
                                    this.vault_switch_error = None;
                                },
                            )),
                    );
            }
            "open" => {
                panel = panel
                    .child(
                        div()
                            .px(px(12.))
                            .text_size(px(12.))
                            .text_color(c(t.text_muted))
                            .child("已有文件夹路径"),
                    )
                    .child(
                        div().px(px(12.)).child(self.welcome_input(
                            TextField::VaultOpenPath,
                            &self.vault_open_path.clone(),
                            "/path/to/vault",
                            cx,
                        )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .px(px(12.))
                            .pt(px(10.))
                            .pb(px(6.))
                            .child(self.small_button(
                                "vault-open-go".into(),
                                "打开",
                                true,
                                cx,
                                |this, cx| this.vault_switcher_open_path(cx),
                            ))
                            .child(self.small_button(
                                "vault-open-browse".into(),
                                "浏览…",
                                false,
                                cx,
                                |this, cx| this.vault_switcher_browse(cx),
                            ))
                            .child(self.small_button(
                                "vault-open-back".into(),
                                "返回",
                                false,
                                cx,
                                |this, _| {
                                    this.vault_switcher_mode = "list";
                                    this.vault_switch_error = None;
                                },
                            )),
                    );
            }
            _ => {
                let mut recents = release::recent_vaults();
                if !recents.iter().any(|p| {
                    std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == current
                }) {
                    recents.insert(0, current.clone());
                }
                for (i, path) in recents.iter().enumerate() {
                    let canon =
                        std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                    let is_current = canon == current;
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    let target = path.clone();
                    let remove_target = path.clone();
                    let trailing: Option<gpui::AnyElement> = if is_current {
                        Some(
                            icon("check", 15., c(t.accent)).into_any_element(),
                        )
                    } else {
                        Some(
                            div()
                                .id(SharedString::from(format!("vault-remove-{i}")))
                                .flex_none()
                                .p(px(4.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(t.bg_hover)))
                                .child(icon("x", 13., c(t.text_faint)))
                                .on_click(cx.listener(move |_this, _, _, cx| {
                                    // Remove from list only; never
                                    // delete the folder. stop so the
                                    // row click doesn't also switch.
                                    cx.stop_propagation();
                                    release::forget_vault(&remove_target);
                                    cx.notify();
                                }))
                                .into_any_element(),
                        )
                    };
                    panel = panel.child(self.switcher_row(
                        format!("vault-recent-{i}"),
                        "vault",
                        name,
                        path.display().to_string(),
                        trailing,
                        cx,
                        move |this, cx| this.switch_vault(target.clone(), cx),
                    ));
                }
                panel = panel
                    .child(
                        div()
                            .h(px(1.))
                            .mx(px(12.))
                            .my(px(6.))
                            .bg(c(t.border)),
                    )
                    .child(self.switcher_row(
                        "vault-open-folder".into(),
                        "folder",
                        "打开其他文件夹…".into(),
                        "选择已有文件夹作为 Vault".into(),
                        None,
                        cx,
                        |this, cx| this.vault_switcher_browse(cx),
                    ))
                    .child(self.switcher_row(
                        "vault-open-path".into(),
                        "folder",
                        "输入路径打开…".into(),
                        "手动填写文件夹路径".into(),
                        None,
                        cx,
                        |this, _| {
                            this.vault_switcher_mode = "open";
                            this.vault_switch_error = None;
                            this.editing_field = Some(TextField::VaultOpenPath);
                        },
                    ))
                    .child(self.switcher_row(
                        "vault-create-new".into(),
                        "folder-plus",
                        "新建 Vault…".into(),
                        "在空位置创建并打开".into(),
                        None,
                        cx,
                        |this, _| {
                            this.vault_switcher_mode = "new";
                            this.vault_switch_error = None;
                            this.editing_field = Some(TextField::VaultNewName);
                        },
                    ));
            }
        }
        if let Some(error) = &self.vault_switch_error {
            panel = panel.child(
                div()
                    .mx(px(12.))
                    .mb(px(6.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(c(t.bg_hover))
                    .text_size(px(12.))
                    .text_color(c(t.text))
                    .child(error.clone()),
            );
        }
        Some(
            crate::overlay_scrim("vault-switcher-scrim")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.vault_switcher_open = false;
                    cx.notify();
                }))
                .child(panel)
                .into_any_element(),
        )
    }

    /// Bottom-right toast (Obsidian notice position): bounded width,
    /// wraps instead of overflowing the status bar, click dismisses,
    /// auto-expires in poll_external.
    pub fn render_toast(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (msg, _) = self.toast.as_ref()?;
        let t = self.theme();
        Some(
            div()
                .id("toast")
                .absolute()
                .right(px(16.))
                .bottom(px(42.))
                .w(px(340.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .occlude()
                .cursor_pointer()
                .text_size(px(self.ui_fs()))
                .line_height(px(19.))
                .text_color(c(t.text))
                .child(msg.clone())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toast = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}
