//! P5 UI surfaces: plugin market (browse/search/detail/install with
//! trust confirmation), theme picker + snippets + CSS import preview,
//! plugin log panel, developer hot-reload. Logic lives in market.rs /
//! theme.rs; this module is presentation + wiring.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Instant, SystemTime};

use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Div, FontWeight, SharedString};

use crate::icons::icon;
use crate::market::{self, CatalogEntry, TrustLevel, VerifiedPackage};
use crate::plugin::PluginKind;
use crate::settings::ThemeKind;
use crate::theme::{self, ThemePack};
use crate::{
    c, modal_drag_surface, modal_drag_zone, modal_resize_handle, overlay_panel, overlay_scrim,
    AppView, ModalKind, TextField,
};

pub enum MarketEvent {
    Registry(Result<market::Registry, String>),
    Package(Result<VerifiedPackage, String>),
    /// GitHub Release 安装：校验后包 + 来源记录。
    Github(Result<(VerifiedPackage, crate::github_install::PluginSource), String>),
    /// GitHub 更新检查结果（插件 id, 最新 tag 或错误）。
    GithubUpdate(String, Result<String, String>),
}

pub struct PendingInstall {
    pub package: VerifiedPackage,
    pub trust: TrustLevel,
    /// GitHub 来源（仓库/tag/资产哈希），市场安装为 None。
    pub source: Option<crate::github_install::PluginSource>,
    /// 确认页是否展开 main.tsx 源码审计。
    pub show_source: bool,
    /// Degradation warning shown in the confirm dialog (e.g.
    /// revocation status could not be checked this session).
    pub warning: Option<String>,
}

pub struct MarketState {
    pub open: bool,
    pub query: String,
    pub entries: Vec<CatalogEntry>,
    pub source_note: String,
    pub detail_id: Option<String>,
    pub busy: bool,
    pub rx: Option<Receiver<MarketEvent>>,
    pub pending: Option<PendingInstall>,
    pub message: Option<String>,
    pub show_logs: bool,
    pub log_filter: Option<String>,
    pub theme_import_path: String,
    pub theme_preview: Option<(ThemePack, String)>,
    /// Last-known revocation list (persisted across sessions,
    /// refreshed on registry fetch).
    pub revoked: Vec<market::RevokedEntry>,
    /// True only when this session fetched the registry (and thus
    /// the revocation list) successfully. When false, installs
    /// warn that revocation status could not be checked; the
    /// cached list is still enforced and installed plugins are
    /// warned about, never auto-disabled.
    pub revocation_known: bool,
    /// 「从 GitHub 安装」输入：owner/repo 或 URL + 可选 tag。
    pub github_repo: String,
    pub github_tag: String,
    pub github_message: Option<String>,
    /// 已查到的 GitHub 更新：插件 id -> 最新 tag。
    pub github_updates: std::collections::HashMap<String, String>,
}

impl Default for MarketState {
    fn default() -> Self {
        let (revoked, _fetched_at) = market::load_revocations();
        MarketState {
            open: false,
            query: String::new(),
            entries: Vec::new(),
            source_note: String::new(),
            detail_id: None,
            busy: false,
            rx: None,
            pending: None,
            message: None,
            show_logs: false,
            log_filter: None,
            theme_import_path: String::new(),
            theme_preview: None,
            revoked,
            revocation_known: false,
            github_repo: String::new(),
            github_tag: String::new(),
            github_message: None,
            github_updates: std::collections::HashMap::new(),
        }
    }
}

impl AppView {
    // -----------------------------------------------------------------
    // Market open / fetch / install
    // -----------------------------------------------------------------

    pub fn open_market(&mut self) {
        self.plugins.market.open = true;
        self.plugins.market.detail_id = None;
        self.plugins.market.message = None;
        if self.plugins.market.entries.is_empty() {
            self.plugins.market.entries = market::builtin_catalog();
            self.plugins.market.source_note = "内置示例目录（离线可用）".into();
        }
        let url = self.core.settings.market_registry_url.trim().to_string();
        if !url.is_empty() && !self.plugins.market.busy {
            self.plugins.market.busy = true;
            let (tx, rx) = channel();
            self.plugins.market.rx = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(MarketEvent::Registry(market::fetch_registry(&url)));
            });
        }
    }

    pub fn market_poll(&mut self) -> bool {
        let mut changed = false;
        let events: Vec<MarketEvent> = match &self.plugins.market.rx {
            Some(rx) => {
                let mut out = Vec::new();
                while let Ok(event) = rx.try_recv() {
                    out.push(event);
                }
                out
            }
            None => Vec::new(),
        };
        for event in events {
            changed = true;
            self.plugins.market.busy = false;
            match event {
                MarketEvent::Registry(Ok(registry)) => {
                    market::save_revocations(&registry.revoked);
                    self.plugins.market.revoked = registry.revoked.clone();
                    self.plugins.market.revocation_known = true;
                    // Remote entries merge over the built-in catalog;
                    // built-in ids keep offline install capability.
                    let mut entries = market::builtin_catalog();
                    for remote in registry.plugins {
                        if let Some(existing) = entries.iter_mut().find(|e| e.id == remote.id) {
                            let builtin = existing.builtin;
                            *existing = remote;
                            existing.builtin = builtin;
                        } else {
                            entries.push(remote);
                        }
                    }
                    self.plugins.market.entries = entries;
                    self.plugins.market.source_note = if self.plugins.market.revoked.is_empty() {
                        "远程注册表 + 内置目录".into()
                    } else {
                        format!(
                            "远程注册表 + 内置目录 · 吊销 {} 条",
                            self.plugins.market.revoked.len()
                        )
                    };
                }
                MarketEvent::Registry(Err(err)) => {
                    eprintln!("obnote: market registry fetch failed: {err}");
                    // Degradation: keep enforcing the cached list,
                    // but installs must warn the status is unchecked.
                    self.plugins.market.revocation_known = false;
                    self.plugins.market.source_note =
                        "远程注册表不可用，显示内置示例目录（离线）；吊销状态无法核对".into();
                }
                MarketEvent::Package(Ok(package)) => {
                    let trust = market::trust_level(
                        package.signer.as_deref(),
                        market::OFFICIAL_PUBLIC_KEYS,
                        &self.plugins.author_trust.keys(),
                    );
                    self.plugins.market.pending = Some(PendingInstall {
                        package,
                        trust,
                        source: None,
                        show_source: false,
                        warning: self.revocation_warning(),
                    });
                }
                MarketEvent::Package(Err(err)) => {
                    self.plugins.market.message = Some(format!("下载/校验失败：{err}"));
                }
                MarketEvent::Github(Ok((package, source))) => {
                    // 吊销先拦（确认时还会复检）。
                    if let Some(revoked) = self
                        .revocation(&package.manifest.id, &package.manifest.version)
                        .cloned()
                    {
                        self.plugins.market.github_message = Some(format!(
                            "⛔「{}」v{} 已被吊销，拒绝安装{}",
                            package.manifest.name,
                            package.manifest.version,
                            if revoked.reason.is_empty() {
                                String::new()
                            } else {
                                format!("：{}", revoked.reason)
                            }
                        ));
                    } else {
                        let trust = market::trust_level(
                            package.signer.as_deref(),
                            market::OFFICIAL_PUBLIC_KEYS,
                            &self.plugins.author_trust.keys(),
                        );
                        self.plugins.market.pending = Some(PendingInstall {
                            package,
                            trust,
                            source: Some(source),
                            show_source: false,
                            warning: self.revocation_warning(),
                        });
                    }
                }
                MarketEvent::Github(Err(err)) => {
                    self.plugins.market.github_message = Some(format!("GitHub 安装失败：{err}"));
                }
                MarketEvent::GithubUpdate(plugin_id, Ok(tag)) => {
                    self.plugins.market.github_updates.insert(plugin_id, tag);
                }
                MarketEvent::GithubUpdate(plugin_id, Err(err)) => {
                    self.plugins.market.github_message =
                        Some(format!("检查 {plugin_id} 更新失败：{err}"));
                }
            }
        }
        changed
    }

    fn installed_version(&self, plugin_id: &str) -> Option<String> {
        self.plugins
            .discovered_plugins
            .iter()
            .find(|d| d.id() == plugin_id)
            .and_then(|d| d.manifest.as_ref().map(|m| m.version.clone()))
    }

    pub fn revocation(&self, id: &str, version: &str) -> Option<&market::RevokedEntry> {
        market::revocation_for(&self.plugins.market.revoked, id, version)
    }

    fn revocation_warning(&self) -> Option<String> {
        if self.plugins.market.revocation_known {
            None
        } else {
            Some(
                "⚠️ 本次未能核对吊销状态（注册表不可达或未配置）。已按本地缓存的吊销列表拦截；若该插件刚被吊销，这里无法得知。"
                    .into(),
            )
        }
    }

    pub fn market_install(&mut self, entry: CatalogEntry) {
        self.plugins.market.message = None;
        // Track gate (defense in depth behind the catalog filter):
        // WASM refused with migration guidance; declarative is a
        // compatibility track, no new installs.
        if entry.kind == PluginKind::Wasm {
            self.plugins.market.message = Some(crate::plugin::WASM_MIGRATION_MSG.into());
            return;
        }
        if entry.kind == PluginKind::Declarative && self.installed_version(&entry.id).is_none() {
            self.plugins.market.message = Some(
                "声明式为内部兼容轨道，已退出公开面，不再提供新安装；请改用 TSX 版本。".into(),
            );
            return;
        }
        if let Some(revoked) = self.revocation(&entry.id, &entry.version).cloned() {
            self.plugins.market.message = Some(format!(
                "⛔「{}」v{} 已被吊销，拒绝安装{}",
                entry.name,
                entry.version,
                if revoked.reason.is_empty() {
                    String::new()
                } else {
                    format!("：{}", revoked.reason)
                }
            ));
            return;
        }
        if let Err(err) = market::check_commit_pin(&entry) {
            self.plugins.market.message = Some(format!("拒绝安装：{err}"));
            return;
        }
        if entry.builtin {
            match market::builtin_package_files(&entry.id) {
                Some(files) => match market::verify_package(&market::tar_write(&files)) {
                    Ok(package) => {
                        // Bundled with the app = official trust level.
                        self.plugins.market.pending = Some(PendingInstall {
                            package,
                            trust: TrustLevel::Official,
                            source: None,
                            show_source: false,
                            warning: self.revocation_warning(),
                        });
                    }
                    Err(err) => {
                        self.plugins.market.message = Some(format!("内置包校验失败：{err}"));
                    }
                },
                None => {
                    self.plugins.market.message = Some("内置包文件缺失".into());
                }
            }
            return;
        }
        let Some(url) = entry.package_url.clone() else {
            self.plugins.market.message = Some("该条目没有 packageUrl，无法下载".into());
            return;
        };
        self.plugins.market.busy = true;
        let (tx, rx) = channel();
        self.plugins.market.rx = Some(rx);
        std::thread::spawn(move || {
            let result = market::download_package(&url).and_then(|bytes| {
                market::check_entry_digest(&entry, &bytes)?;
                market::verify_package(&bytes)
            });
            let _ = tx.send(MarketEvent::Package(result));
        });
    }

    /// 从 GitHub Release 安装：解析输入 → 后台拉取校验 → 确认页。
    pub fn github_install_start(&mut self) {
        self.plugins.market.github_message = None;
        let repo = match crate::github_install::parse_repo_input(&self.plugins.market.github_repo) {
            Ok(repo) => repo,
            Err(err) => {
                self.plugins.market.github_message = Some(err);
                return;
            }
        };
        let tag = {
            let t = self.plugins.market.github_tag.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        };
        self.plugins.market.busy = true;
        self.plugins.market.github_message = Some(format!(
            "正在从 GitHub 拉取 {}/{} {}…",
            repo.owner,
            repo.repo,
            tag.as_deref().unwrap_or("latest release")
        ));
        let (tx, rx) = channel();
        self.plugins.market.rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::github_install::fetch_package(&repo, tag.as_deref());
            let _ = tx.send(MarketEvent::Github(result));
        });
    }

    /// 检查所有 GitHub 来源插件的更新（latest release tag 对比）。
    pub fn github_check_updates(&mut self) {
        let sources = crate::github_install::load_sources(&self.core.index.root);
        if sources.is_empty() {
            self.plugins.market.github_message =
                Some("尚无从 GitHub 安装的插件（安装后这里可检查更新）".into());
            return;
        }
        self.plugins.market.busy = true;
        self.plugins.market.github_message = Some("正在检查 GitHub 更新…".into());
        let (tx, rx) = channel();
        self.plugins.market.rx = Some(rx);
        let installed: std::collections::HashMap<String, String> = self
            .plugins
            .discovered_plugins
            .iter()
            .filter_map(|d| {
                d.manifest
                    .as_ref()
                    .map(|m| (d.id().to_string(), m.version.clone()))
            })
            .collect();
        let revoked = self.plugins.market.revoked.clone();
        std::thread::spawn(move || {
            for (plugin_id, source) in sources {
                let result = (|| -> Result<String, String> {
                    let repo = crate::github_install::parse_repo_input(&source.repo)?;
                    let release = crate::github_install::fetch_release(&repo, None)?;
                    let version = installed.get(&plugin_id).cloned().unwrap_or_default();
                    if !crate::github_install::tag_is_newer(&release.tag_name, &version) {
                        return Ok(String::new());
                    }
                    let new_version = release.tag_name.trim_start_matches('v');
                    if market::revocation_for(&revoked, &plugin_id, new_version).is_some() {
                        return Ok(String::new());
                    }
                    Ok(release.tag_name)
                })();
                // 空 tag = 无更新，不打扰。
                match result {
                    Ok(tag) if tag.is_empty() => {}
                    other => {
                        let _ = tx.send(MarketEvent::GithubUpdate(plugin_id, other));
                    }
                }
            }
        });
    }

    /// 更新某个 GitHub 来源插件到指定 tag（走同一确认管线）。
    pub fn github_update_plugin(&mut self, plugin_id: &str, tag: &str) {
        let sources = crate::github_install::load_sources(&self.core.index.root);
        let Some(source) = sources.get(plugin_id) else {
            return;
        };
        self.plugins.market.github_repo = source.repo.clone();
        self.plugins.market.github_tag = tag.to_string();
        self.github_install_start();
    }

    /// Confirm a pending install. `trust_author` records the signer
    /// key (unknown-signer flow) before installing.
    pub fn market_confirm_install(&mut self, trust_author: bool) {
        let Some(pending) = self.plugins.market.pending.take() else {
            return;
        };
        // Re-check revocation at confirm time (list may have
        // refreshed while the dialog was open).
        if let Some(revoked) = self
            .revocation(
                &pending.package.manifest.id,
                &pending.package.manifest.version,
            )
            .cloned()
        {
            self.plugins.market.message = Some(format!(
                "⛔「{}」v{} 已被吊销，拒绝安装{}",
                pending.package.manifest.name,
                pending.package.manifest.version,
                if revoked.reason.is_empty() {
                    String::new()
                } else {
                    format!("：{}", revoked.reason)
                }
            ));
            return;
        }
        if trust_author {
            if let Some(signer) = &pending.package.signer {
                self.plugins
                    .author_trust
                    .trust(signer, &pending.package.manifest.author);
            }
        }
        match market::install_package(&self.core.index.root, &pending.package) {
            Ok(outcome) => {
                let mut message = format!(
                    "已{}「{}」v{}（未启用，在第三方插件页启用并审批权限）",
                    if outcome.is_update {
                        "更新"
                    } else {
                        "安装"
                    },
                    outcome.manifest.name,
                    outcome.manifest.version
                );
                if !outcome.expanded_permissions.is_empty() {
                    message.push_str(&format!(
                        "；新版本扩大权限：{}，启用时需重新审批",
                        outcome
                            .expanded_permissions
                            .iter()
                            .map(|p| p.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if let Some(signer) = &outcome.signer {
                    message.push_str(&format!("；签名者指纹 {}", market::fingerprint(signer)));
                }
                if outcome.backup.is_some() {
                    message.push_str("；旧版已备份，可回滚");
                }
                if let Some(source) = pending.source.clone() {
                    crate::github_install::record_source(
                        &self.core.index.root,
                        &outcome.manifest.id,
                        source,
                    );
                    self.plugins
                        .market
                        .github_updates
                        .remove(&outcome.manifest.id);
                }
                self.plugins.market.message = Some(message.clone());
                self.plugins.market.github_message = Some(message);
                self.core.status_msg = format!("插件 {} 已安装（未启用）", outcome.manifest.id);
                self.reload_plugins();
                self.snapshot_plugin_mtimes();
            }
            Err(err) => {
                self.plugins.market.message = Some(format!("安装失败：{err}"));
            }
        }
    }

    // -----------------------------------------------------------------
    // Developer hot reload + plugin logs
    // -----------------------------------------------------------------

    pub fn snapshot_plugin_mtimes(&mut self) {
        self.plugins.plugin_mtimes = plugin_file_mtimes(&self.core.index.root);
    }

    /// Dev mode: poll enabled plugins' files; on change, reload.
    /// A broken edit keeps the previously loaded runtime and reports
    /// the error instead of unloading a working plugin.
    pub fn hot_reload_check(&mut self) -> bool {
        if !self.core.settings.plugin_dev_hot_reload {
            return false;
        }
        if self.plugins.last_hot_reload_check.elapsed() < std::time::Duration::from_millis(800) {
            return false;
        }
        self.plugins.last_hot_reload_check = Instant::now();
        let current = plugin_file_mtimes(&self.core.index.root);
        if current == self.plugins.plugin_mtimes {
            return false;
        }
        let changed_ids: Vec<String> = current
            .iter()
            .filter(|(id, mtime)| self.plugins.plugin_mtimes.get(*id) != Some(mtime))
            .map(|(id, _)| id.clone())
            .collect();
        self.plugins.plugin_mtimes = current;
        let relevant: Vec<String> = changed_ids
            .into_iter()
            .filter(|id| self.core.settings.enabled_plugins.contains(id))
            .collect();
        if relevant.is_empty() {
            return false;
        }
        // Validate first: only reload when every changed plugin still
        // discovers cleanly; otherwise keep the old runtime running.
        let discovered = crate::plugin_host::discover(&self.core.index.root);
        let broken: Vec<String> = relevant
            .iter()
            .filter(|id| {
                discovered
                    .iter()
                    .find(|d| d.id() == id.as_str())
                    .map(|d| d.error.is_some())
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        if !broken.is_empty() {
            for id in &broken {
                let reason = discovered
                    .iter()
                    .find(|d| d.id() == id.as_str())
                    .and_then(|d| d.error.clone())
                    .unwrap_or_else(|| "插件目录已移除".into());
                self.plugins
                    .plugin_errors
                    .insert(id.clone(), format!("热重载失败，保留旧版：{reason}"));
                self.push_plugin_log(id, &format!("热重载失败，保留旧版：{reason}"));
            }
            self.core.status_msg = format!("插件热重载失败（保留旧版）：{}", broken.join(", "));
            return true;
        }
        self.reload_plugins();
        for id in &relevant {
            self.push_plugin_log(id, "已热重载");
            // Re-render open views against the new code right away.
            if let Some((pid, view_id)) = self.plugins.plugin_sidebar.clone() {
                if &pid == id {
                    self.refresh_plugin_view(&pid, &view_id);
                }
            }
            if self.plugins.plugin_settings_cache.contains_key(id) {
                self.refresh_plugin_settings(id);
            }
        }
        self.core.status_msg = format!("插件已热重载：{}", relevant.join(", "));
        true
    }

    pub fn push_plugin_log(&mut self, plugin_id: &str, message: &str) {
        self.plugins
            .plugin_logs
            .push((plugin_id.to_string(), message.to_string()));
        if self.plugins.plugin_logs.len() > 500 {
            self.plugins.plugin_logs.drain(..100);
        }
    }

    // -----------------------------------------------------------------
    // Theme selection / import
    // -----------------------------------------------------------------

    pub fn all_themes(&self) -> Vec<ThemePack> {
        let mut themes = theme::builtin_themes();
        for custom in &self.prefs.custom_themes {
            if let Some(existing) = themes.iter_mut().find(|t| t.id == custom.id) {
                *existing = custom.clone();
            } else {
                themes.push(custom.clone());
            }
        }
        themes
    }

    pub fn active_theme_pack(&self) -> ThemePack {
        self.all_themes()
            .into_iter()
            .find(|t| t.id == self.core.settings.theme_id)
            .unwrap_or_else(|| {
                theme::builtin_themes()
                    .into_iter()
                    .find(|t| {
                        t.id == match self.core.settings.theme {
                            ThemeKind::Dark => "dark",
                            ThemeKind::Light => "light",
                        }
                    })
                    .unwrap()
            })
    }

    pub fn select_theme(&mut self, pack: &ThemePack) {
        self.core.settings.theme_id = pack.id.clone();
        self.core.settings.theme = pack.base;
        // The pack's own accent shows until the user picks one.
        self.core.settings.accent_override = false;
        self.persist_settings();
    }

    fn import_theme_from_path(&mut self) {
        let path = self.plugins.market.theme_import_path.trim().to_string();
        if path.is_empty() {
            self.plugins.market.message =
                Some("先填写主题文件路径（.json 主题包或 Obsidian theme.css）".into());
            return;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                self.plugins.market.message = Some(format!("读取主题文件失败：{err}"));
                return;
            }
        };
        let file_name = std::path::Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "imported".into());
        let slug: String = file_name
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        let result = if path.ends_with(".css") {
            theme::import_obsidian_css(&text, &format!("css-{slug}"), &file_name)
                .map(|(pack, mapped, ignored)| {
                    (
                        pack,
                        format!("CSS 变量导入：映射 {mapped} 个，忽略 {ignored} 个（不支持的变量/规则）"),
                    )
                })
        } else {
            serde_json::from_str::<ThemePack>(&text)
                .map_err(|e| format!("主题包 JSON 解析失败：{e}"))
                .and_then(|pack| pack.validate().map(|_| (pack, "主题包校验通过".into())))
        };
        match result {
            Ok((pack, note)) => {
                self.plugins.market.theme_preview = Some((pack, note));
                self.plugins.market.message = None;
            }
            Err(err) => {
                self.plugins.market.message = Some(err);
            }
        }
    }

    fn confirm_theme_import(&mut self) {
        let Some((pack, _)) = self.plugins.market.theme_preview.take() else {
            return;
        };
        let rel = format!(".obnote/themes/{}.json", pack.id);
        let json = serde_json::to_string_pretty(&pack).unwrap_or_default();
        match crate::vaultfs::atomic_write(&self.core.index.root, &rel, json.as_bytes()) {
            Ok(()) => {
                self.prefs.custom_themes = theme::load_custom_themes(&self.core.index.root);
                self.select_theme(&pack);
                self.plugins.market.message = Some(format!("主题「{}」已导入并启用", pack.name));
            }
            Err(err) => {
                self.plugins.market.message = Some(format!("保存主题失败：{err}"));
            }
        }
    }

    // -----------------------------------------------------------------
    // Rendering: appearance section (theme cards / snippets / import)
    // -----------------------------------------------------------------

    pub fn appearance_theme_section(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let mut section = div().flex().flex_col().gap(px(10.)).py(px(14.));
        section = section.child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child("主题"),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child("design tokens 主题包；插件界面跟随主题"),
                ),
        );
        let mut grid = div().flex().flex_wrap().gap(px(10.));
        for pack in self.all_themes() {
            let resolved = theme::resolve(&pack, None, &[]);
            let selected = self.core.settings.theme_id == pack.id;
            let pack_click = pack.clone();
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("theme-card-{}", pack.id)))
                    .w(px(148.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(10.))
                    .rounded(px(resolved.radius.max(6.)))
                    .bg(c(resolved.bg_secondary))
                    .border_1()
                    .border_color(c(if selected { resolved.accent } else { t.border }))
                    .when(selected, |d| d.border_2())
                    .hover(|s| s.opacity(0.9))
                    .child(
                        div()
                            .h(px(44.))
                            .rounded(px(6.))
                            .bg(c(resolved.bg_primary))
                            .border_1()
                            .border_color(c(resolved.border))
                            .p(px(7.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .h(px(6.))
                                    .w(px(64.))
                                    .rounded_full()
                                    .bg(c(resolved.text)),
                            )
                            .child(
                                div()
                                    .h(px(5.))
                                    .w(px(92.))
                                    .rounded_full()
                                    .bg(c(resolved.text_muted)),
                            )
                            .child(
                                div()
                                    .h(px(5.))
                                    .w(px(40.))
                                    .rounded_full()
                                    .bg(c(resolved.accent)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(resolved.text))
                                    .child(pack.name.clone()),
                            )
                            .when(selected, |d| d.child(icon("check", 13., c(t.accent)))),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(c(resolved.text_muted))
                            .child(format!(
                                "{} · {}",
                                match pack.base {
                                    ThemeKind::Dark => "深色",
                                    ThemeKind::Light => "浅色",
                                },
                                if pack.author.is_empty() {
                                    "自定义"
                                } else {
                                    &pack.author
                                }
                            )),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_theme(&pack_click);
                        cx.notify();
                    })),
            );
        }
        section = section.child(grid);

        // Snippets.
        let mut snippets = theme::builtin_snippets();
        for custom in &self.prefs.custom_snippets {
            if !snippets.iter().any(|s| s.id == custom.id) {
                snippets.push(custom.clone());
            }
        }
        let mut snippet_row = div().flex().flex_wrap().gap(px(8.)).items_center().child(
            div()
                .text_size(px(12.))
                .text_color(c(t.text_muted))
                .child("Snippets（token 覆盖片段）"),
        );
        for snippet in snippets {
            let enabled = self.core.settings.enabled_snippets.contains(&snippet.id);
            let sid = snippet.id.clone();
            snippet_row = snippet_row.child(
                div()
                    .id(SharedString::from(format!("snippet-{sid}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .text_size(px(12.))
                    .when(enabled, |d| {
                        d.bg(rgb(t.accent_deep).opacity(0.18))
                            .text_color(c(t.accent))
                            .border_1()
                            .border_color(c(t.accent))
                    })
                    .when(!enabled, |d| {
                        d.bg(c(t.bg_hover))
                            .text_color(c(t.text_muted))
                            .border_1()
                            .border_color(c(t.border))
                    })
                    .hover(|s| s.opacity(0.85))
                    .child(snippet.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.core.settings.enabled_snippets.contains(&sid) {
                            this.core.settings.enabled_snippets.retain(|id| id != &sid);
                        } else {
                            this.core.settings.enabled_snippets.push(sid.clone());
                        }
                        this.persist_settings();
                        cx.notify();
                    })),
            );
        }
        section = section.child(snippet_row);

        // Import theme file (JSON pack or Obsidian theme.css subset).
        section = section.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(t.text_muted))
                        .child("导入主题：填写 .json 主题包或 Obsidian theme.css 路径（CSS 只映射变量子集），预览确认后保存到 .obnote/themes/。"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.text_field_control(
                            TextField::ThemeImportPath,
                            &self.plugins.market.theme_import_path.clone(),
                            "/path/to/theme.css",
                            cx,
                        ))
                        .child(self.small_button(
                            "theme-import-preview".into(),
                            "预览导入",
                            false,
                            cx,
                            |this, _cx| this.import_theme_from_path(),
                        )),
                ),
        );
        if let Some((pack, note)) = &self.plugins.market.theme_preview {
            let resolved = theme::resolve(pack, None, &[]);
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(c(resolved.bg_primary))
                    .border_1()
                    .border_color(c(resolved.border))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(self.ui_fs()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(resolved.text))
                                    .child(format!("预览：{}", pack.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(resolved.text_muted))
                                    .child(note.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(resolved.accent))
                                    .child("强调色 / 链接示例"),
                            ),
                    )
                    .child(div().flex_1())
                    .child(self.small_button(
                        "theme-import-cancel".into(),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.plugins.market.theme_preview = None,
                    ))
                    .child(self.small_button(
                        "theme-import-confirm".into(),
                        "保存并启用",
                        true,
                        cx,
                        |this, _cx| this.confirm_theme_import(),
                    )),
            );
        }
        if let Some(message) = &self.plugins.market.message {
            section = section.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(message.clone()),
            );
        }
        section
    }

    // -----------------------------------------------------------------
    // Rendering: plugin logs section (community plugins page)
    // -----------------------------------------------------------------

    pub fn plugin_logs_section(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(14.))
            .border_t_1()
            .border_color(c(t.border));
        section = section.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child("插件日志"),
                )
                .child(self.small_button(
                    "plugin-logs-toggle".into(),
                    if self.plugins.market.show_logs {
                        "收起"
                    } else {
                        "展开"
                    },
                    false,
                    cx,
                    |this, _cx| this.plugins.market.show_logs = !this.plugins.market.show_logs,
                ))
                .child(self.small_button(
                    "plugin-logs-clear".into(),
                    "清空",
                    false,
                    cx,
                    |this, _cx| this.plugins.plugin_logs.clear(),
                )),
        );
        if self.plugins.market.show_logs {
            // Filter chips: all + plugins that have logged.
            let mut ids: Vec<String> = Vec::new();
            for (id, _) in &self.plugins.plugin_logs {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            let mut chips = div().flex().flex_wrap().gap(px(6.));
            let all_selected = self.plugins.market.log_filter.is_none();
            chips = chips.child(
                div()
                    .id("log-filter-all")
                    .px(px(9.))
                    .py(px(3.))
                    .rounded_full()
                    .text_size(px(11.))
                    .bg(c(if all_selected {
                        t.bg_active
                    } else {
                        t.bg_hover
                    }))
                    .text_color(c(t.text))
                    .child("全部")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.plugins.market.log_filter = None;
                        cx.notify();
                    })),
            );
            for id in ids {
                let selected = self.plugins.market.log_filter.as_deref() == Some(id.as_str());
                let id_click = id.clone();
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("log-filter-{id}")))
                        .px(px(9.))
                        .py(px(3.))
                        .rounded_full()
                        .text_size(px(11.))
                        .bg(c(if selected { t.bg_active } else { t.bg_hover }))
                        .text_color(c(t.text))
                        .child(id)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.plugins.market.log_filter = Some(id_click.clone());
                            cx.notify();
                        })),
                );
            }
            section = section.child(chips);
            let lines: Vec<&(String, String)> = self
                .plugins
                .plugin_logs
                .iter()
                .filter(|(id, _)| {
                    self.plugins
                        .market
                        .log_filter
                        .as_deref()
                        .map(|f| f == id)
                        .unwrap_or(true)
                })
                .rev()
                .take(100)
                .collect();
            if lines.is_empty() {
                section = section.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_faint))
                        .child("暂无日志。插件调用 log host 方法后会汇聚到这里。"),
                );
            } else {
                let mut list = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(c(t.code_bg))
                    .border_1()
                    .border_color(c(t.border));
                for (id, message) in lines {
                    list = list.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .text_size(px(11.))
                            .child(div().flex_none().text_color(c(t.accent)).child(id.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_color(c(t.code_fg))
                                    .child(message.clone()),
                            ),
                    );
                }
                section = section.child(list);
            }
        }
        section
    }

    // -----------------------------------------------------------------
    // Rendering: market overlay + install confirmation
    // -----------------------------------------------------------------

    fn trust_badge(&self, entry: &CatalogEntry) -> (&'static str, u32) {
        if entry.builtin {
            ("已验证（官方）", 0x4caf7d)
        } else {
            ("社区", self.theme().text_faint)
        }
    }

    pub fn render_market_overlay(
        &self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.plugins.market.open {
            return None;
        }
        let t = self.theme();
        let query = self.plugins.market.query.to_lowercase();
        let mut body = div().flex().flex_col().gap(px(12.));

        if let Some(detail_id) = &self.plugins.market.detail_id {
            if let Some(entry) = self
                .plugins
                .market
                .entries
                .iter()
                .find(|e| &e.id == detail_id)
                .cloned()
            {
                body = body.child(self.market_detail(&entry, cx));
            }
        } else {
            let mut grid = div().flex().flex_wrap().gap(px(12.));
            for entry in self.plugins.market.entries.iter().filter(|e| {
                // TSX is the only public track: non-TSX entries are
                // not offered for new install. Already-installed
                // declarative plugins still see their entry so updates
                // (e.g. a TSX rewrite) remain reachable.
                (e.kind == PluginKind::Tsx || self.installed_version(&e.id).is_some())
                    && (query.is_empty()
                        || e.name.to_lowercase().contains(&query)
                        || e.description.to_lowercase().contains(&query)
                        || e.author.to_lowercase().contains(&query))
            }) {
                grid = grid.child(self.market_card(entry, cx));
            }
            body = body.child(grid);
        }

        let (modal_w, modal_h) = crate::settings::clamp_modal_size(
            self.prefs.market_modal_w,
            self.prefs.market_modal_h,
            win_w,
            win_h,
        );
        let modal_pos =
            crate::settings::modal_pos(self.prefs.market_modal_pos, modal_w, modal_h, win_w, win_h);
        let modal = modal_drag_surface(
            overlay_panel(cx)
                .id("market-modal")
                .absolute()
                .left(px(modal_pos.0))
                .top(px(modal_pos.1))
                .w(px(modal_w))
                .h(px(modal_h))
                .flex()
                .flex_col()
                .rounded(px(t.radius.max(10.)))
                .overflow_hidden()
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(24.))
                        .pt(px(20.))
                        .pb(px(12.))
                        .child(modal_drag_zone(
                            div()
                                .id("market-drag-title")
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(icon("puzzle", 20., c(t.accent)))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(t.text))
                                                .child("插件市场"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(c(t.text_faint))
                                                .child(format!(
                                                    "{}{}",
                                                    self.plugins.market.source_note,
                                                    if self.plugins.market.busy {
                                                        " · 加载中…"
                                                    } else {
                                                        ""
                                                    }
                                                )),
                                        ),
                                ),
                            ModalKind::Market,
                            modal_pos,
                            modal_w,
                            modal_h,
                            win_w,
                            win_h,
                            cx,
                        ))
                        .child(modal_drag_zone(
                            div().id("market-drag-blank").flex_1().h(px(36.)),
                            ModalKind::Market,
                            modal_pos,
                            modal_w,
                            modal_h,
                            win_w,
                            win_h,
                            cx,
                        ))
                        .child(self.text_field_control(
                            TextField::MarketSearch,
                            &self.plugins.market.query.clone(),
                            "搜索插件…",
                            cx,
                        ))
                        .child(
                            div()
                                .id("market-close")
                                .size(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .hover(|s| s.bg(c(t.bg_hover)))
                                .child(icon("x", 15., c(t.text_muted)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.plugins.market.open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(self.plugins.market.message.clone(), |d, message| {
                    d.child(
                        div()
                            .mx(px(24.))
                            .mb(px(4.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(t.accent_deep).opacity(0.12))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text))
                            .child(message),
                    )
                })
                .child(
                    div()
                        .id("market-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .px(px(24.))
                        .pb(px(20.))
                        .child(body),
                )
                .child(modal_resize_handle(
                    ModalKind::Market,
                    modal_w,
                    modal_h,
                    modal_pos,
                    &t,
                    cx,
                )),
            cx,
        );
        Some(
            modal_drag_surface(
                overlay_scrim("market-scrim")
                    .bg(rgb(0x000000).opacity(t.scrim))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                            this.plugins.market.open = false;
                            cx.notify();
                        }),
                    ),
                cx,
            )
            .child(modal)
            .into_any_element(),
        )
    }

    fn market_card(&self, entry: &CatalogEntry, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let t = self.theme();
        let installed = self.installed_version(&entry.id);
        let revoked = self.revocation(&entry.id, &entry.version).cloned();
        let has_update = installed
            .as_ref()
            .map(|v| market::update_available(entry, v, &self.plugins.market.revoked))
            .unwrap_or(false);
        let (badge, badge_color) = if revoked.is_some() {
            ("已吊销", 0xe06a5a)
        } else {
            self.trust_badge(entry)
        };
        let entry_detail = entry.clone();
        let entry_install = entry.clone();
        div()
            .id(SharedString::from(format!("market-card-{}", entry.id)))
            .w(px(400.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .p(px(14.))
            .rounded(px(t.radius.max(8.)))
            .bg(c(t.bg_secondary))
            .border_1()
            .border_color(c(if revoked.is_some() {
                0xe06a5a
            } else {
                t.border
            }))
            .hover(|s| s.border_color(c(t.accent)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(
                        "puzzle",
                        17.,
                        c(if revoked.is_some() {
                            0xe06a5a
                        } else {
                            t.accent
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgb(badge_color).opacity(0.16))
                            .text_size(px(10.))
                            .text_color(c(badge_color))
                            .child(badge),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(c(t.text_muted))
                    .child(entry.description.clone()),
            )
            .when_some(revoked.clone(), |d, revoked| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(0xe06a5a))
                        .child(if revoked.reason.is_empty() {
                            "此版本已被吊销，不可安装。".to_string()
                        } else {
                            format!("吊销原因：{}", revoked.reason)
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(format!(
                                "{} · v{} · {} · ↓ {}",
                                entry.author,
                                entry.version,
                                entry.kind.label(),
                                entry.downloads
                            )),
                    )
                    .child(self.small_button(
                        format!("market-detail-{}", entry.id),
                        "详情",
                        false,
                        cx,
                        move |this, _cx| {
                            this.plugins.market.detail_id = Some(entry_detail.id.clone());
                        },
                    ))
                    .child(if revoked.is_some() {
                        self.small_button(
                            format!("market-revoked-{}", entry.id),
                            "已吊销",
                            false,
                            cx,
                            |_this, _cx| {},
                        )
                    } else if has_update {
                        self.small_button(
                            format!("market-update-{}", entry.id),
                            "更新",
                            true,
                            cx,
                            move |this, _cx| this.market_install(entry_install.clone()),
                        )
                    } else if installed.is_some() {
                        self.small_button(
                            format!("market-installed-{}", entry.id),
                            "已安装",
                            false,
                            cx,
                            |_this, _cx| {},
                        )
                    } else {
                        self.small_button(
                            format!("market-install-{}", entry.id),
                            "安装",
                            true,
                            cx,
                            move |this, _cx| this.market_install(entry_install.clone()),
                        )
                    }),
            )
    }

    fn market_detail(&self, entry: &CatalogEntry, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let installed = self.installed_version(&entry.id);
        let revoked = self.revocation(&entry.id, &entry.version).cloned();
        let has_update = installed
            .as_ref()
            .map(|v| market::update_available(entry, v, &self.plugins.market.revoked))
            .unwrap_or(false);
        let (badge, badge_color) = if revoked.is_some() {
            ("已吊销", 0xe06a5a)
        } else {
            self.trust_badge(entry)
        };
        let entry_install = entry.clone();
        let mut permissions = div().flex().flex_wrap().gap(px(6.));
        if entry.permissions.is_empty() {
            permissions = permissions.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child("不请求任何敏感权限"),
            );
        }
        for perm in &entry.permissions {
            permissions = permissions.child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(c(t.bg_hover))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(11.))
                    .text_color(c(t.text_muted))
                    .child(format!("{} · {}", perm.as_str(), perm.describe().0)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.small_button(
                        "market-back".into(),
                        "← 返回列表",
                        false,
                        cx,
                        |this, _cx| this.plugins.market.detail_id = None,
                    ))
                    .child(icon("puzzle", 20., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(entry.name.clone()),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgb(badge_color).opacity(0.16))
                            .text_size(px(11.))
                            .text_color(c(badge_color))
                            .child(badge),
                    )
                    .child(if revoked.is_some() {
                        self.small_button(
                            format!("market-detail-revoked-{}", entry.id),
                            "已吊销，不可安装",
                            false,
                            cx,
                            |_this, _cx| {},
                        )
                    } else if has_update {
                        self.small_button(
                            format!("market-detail-update-{}", entry.id),
                            &format!("更新到 v{}", entry.version),
                            true,
                            cx,
                            move |this, _cx| this.market_install(entry_install.clone()),
                        )
                    } else if installed.is_some() {
                        self.small_button(
                            format!("market-detail-installed-{}", entry.id),
                            "已安装",
                            false,
                            cx,
                            |_this, _cx| {},
                        )
                    } else {
                        self.small_button(
                            format!("market-detail-install-{}", entry.id),
                            "安装",
                            true,
                            cx,
                            move |this, _cx| this.market_install(entry_install.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child(format!(
                        "{} · {} · v{} · {} · 下载 {}（占位）{}",
                        entry.id,
                        entry.author,
                        entry.version,
                        entry.kind.label(),
                        entry.downloads,
                        installed
                            .as_ref()
                            .map(|v| format!(" · 已安装 v{v}"))
                            .unwrap_or_default()
                    )),
            )
            .when_some(revoked.clone(), |d, revoked| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe06a5a).opacity(0.12))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(0xe06a5a))
                        .child(if revoked.reason.is_empty() {
                            "⛔ 此版本已被吊销，不可安装；已安装的副本请在第三方插件页禁用。"
                                .to_string()
                        } else {
                            format!("⛔ 此版本已被吊销：{}。已安装的副本请在第三方插件页禁用。", revoked.reason)
                        }),
                )
            })
            .child(
                div()
                    .text_size(px(self.ui_fs()))
                    .line_height(px(20.))
                    .text_color(c(t.text))
                    .child(entry.description.clone()),
            )
            .when(
                entry.commit.is_some() || entry.package_sha256.is_some() || entry.files_sha256.is_some(),
                |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(c(t.text_muted))
                            .child(format!(
                                "钉住校验：{}{}{}",
                                entry
                                    .commit
                                    .as_ref()
                                    .map(|commit| format!("commit {} ", &commit[..commit.len().min(12)]))
                                    .unwrap_or_default(),
                                if entry.package_sha256.is_some() {
                                    "包摘要 SHA-256 "
                                } else {
                                    ""
                                },
                                if entry.files_sha256.is_some() {
                                    "逐文件摘要"
                                } else {
                                    ""
                                },
                            )),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child("权限清单（启用时逐项审批，宿主每次调用复检）"),
                    )
                    .child(permissions),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(c(t.text_muted))
                    .child(
                        "安装流程：下载 → 验签（Ed25519，篡改即拒）→ 静态校验 → 安装（默认不启用）→ 你在第三方插件页启用并审批权限。未签名包会明确警告；未知签名者需确认指纹。",
                    ),
            )
    }

    pub fn render_install_confirm(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let pending = self.plugins.market.pending.as_ref()?;
        let t = self.theme();
        let manifest = &pending.package.manifest;
        let (banner, banner_color) = match pending.trust {
            TrustLevel::Official => (
                "已验证：官方内置/官方签名。安装后仍需启用并审批权限。".to_string(),
                0x4caf7d,
            ),
            TrustLevel::TrustedAuthor => (
                "已信任作者：签名来自你此前确认过的作者密钥。".to_string(),
                0x4caf7d,
            ),
            TrustLevel::UnknownSigner => (
                format!(
                    "未知签名者：请核对指纹 {} 与作者公布的一致，再信任并安装。",
                    pending
                        .package
                        .signer
                        .as_deref()
                        .map(market::fingerprint)
                        .unwrap_or_default()
                ),
                0xe8a13a,
            ),
            TrustLevel::Unsigned => (
                "⚠️ 此插件包未签名，无法验证来源与完整性。安装后仍受受限模式与逐权限审批约束，但请确认你信任它的来源。"
                    .to_string(),
                0xe06a5a,
            ),
        };
        let mut permissions = div().flex().flex_col().gap(px(6.));
        if manifest.permissions.is_empty() {
            permissions = permissions.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child("不请求任何敏感权限。"),
            );
        }
        for perm in &manifest.permissions {
            let (label, desc) = perm.describe();
            permissions = permissions.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(icon("check", 14., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text))
                            .child(format!("{label}（{}）— {desc}", perm.as_str())),
                    ),
            );
        }
        let modal = overlay_panel(cx)
            .id("install-confirm-modal")
            .w(px(480.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(24.))
            .rounded(px(t.radius.max(10.)))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon("puzzle", 20., c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(format!("安装「{}」？", manifest.name)),
                            )
                            .child(div().text_size(px(11.)).text_color(c(t.text_faint)).child(
                                format!(
                                    "{} · v{} · {} · {}",
                                    manifest.id,
                                    manifest.version,
                                    manifest.kind.label(),
                                    pending.trust.label()
                                ),
                            )),
                    ),
            )
            .child(
                div()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(rgb(banner_color).opacity(0.12))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(c(banner_color))
                    .child(banner),
            )
            .when_some(pending.warning.clone(), |d, warning| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe8a13a).opacity(0.12))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(0xe8a13a))
                        .child(warning),
                )
            })
            .when_some(pending.source.clone(), |d, source| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(c(t.bg_primary))
                        .border_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.text))
                                .child(format!("来源：GitHub {} · {}", source.repo, source.tag)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(t.text_faint))
                                .child(format!(
                                    "资产 sha256：{}…",
                                    &source.asset_sha256[..source.asset_sha256.len().min(16)]
                                )),
                        )
                        .child(self.small_button(
                            "install-show-source".into(),
                            if pending.show_source {
                                "收起 main.tsx 源码"
                            } else {
                                "查看 main.tsx 源码（安装前审计）"
                            },
                            false,
                            cx,
                            |this, _cx| {
                                if let Some(p) = this.plugins.market.pending.as_mut() {
                                    p.show_source = !p.show_source;
                                }
                            },
                        ))
                        .when(pending.show_source, |d| {
                            let code = pending
                                .package
                                .files
                                .iter()
                                .find(|(n, _)| n == "main.tsx")
                                .map(|(_, b)| {
                                    String::from_utf8_lossy(b)
                                        .chars()
                                        .take(4000)
                                        .collect::<String>()
                                })
                                .unwrap_or_else(|| "（包内无 main.tsx）".into());
                            d.child(
                                div()
                                    .max_h(px(220.))
                                    .overflow_hidden()
                                    .text_size(px(11.))
                                    .line_height(px(15.))
                                    .text_color(c(t.text_muted))
                                    .child(code),
                            )
                        }),
                )
            })
            .child(permissions)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(self.small_button(
                        "install-cancel".into(),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.plugins.market.pending = None,
                    ))
                    .when(pending.trust == TrustLevel::UnknownSigner, |d| {
                        d.child(self.small_button(
                            "install-trust-author".into(),
                            "信任此作者并安装",
                            true,
                            cx,
                            |this, _cx| this.market_confirm_install(true),
                        ))
                    })
                    .child(self.small_button(
                        "install-confirm".into(),
                        if pending.trust == TrustLevel::Unsigned {
                            "仍要安装"
                        } else {
                            "安装（不启用）"
                        },
                        pending.trust != TrustLevel::UnknownSigner,
                        cx,
                        |this, _cx| this.market_confirm_install(false),
                    )),
            );
        Some(
            overlay_scrim("install-confirm-scrim")
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        // Click outside an install confirm = cancel.
                        this.plugins.market.pending = None;
                        cx.notify();
                    }),
                )
                .child(modal)
                .into_any_element(),
        )
    }
}

fn plugin_file_mtimes(vault_root: &std::path::Path) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let dir = crate::plugin_host::plugins_dir(vault_root);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let mut latest = 0u64;
            // Fixed entry files plus TSX source modules.
            let mut names: Vec<String> = ["manifest.json", "plugin.json"]
                .iter()
                .map(|n| n.to_string())
                .collect();
            if let Ok(files) = std::fs::read_dir(&path) {
                for file in files.flatten() {
                    let name = file.file_name().to_string_lossy().into_owned();
                    if name.ends_with(".tsx") || name.ends_with(".ts") {
                        names.push(name);
                    }
                }
            }
            for name in &names {
                if let Ok(meta) = std::fs::metadata(path.join(name)) {
                    if let Ok(modified) = meta.modified() {
                        if let Ok(dur) = modified.duration_since(SystemTime::UNIX_EPOCH) {
                            latest = latest.max(dur.as_millis() as u64);
                        }
                    }
                }
            }
            out.insert(id, latest);
        }
    }
    out
}
