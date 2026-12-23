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
}
