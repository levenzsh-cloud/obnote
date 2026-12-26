//! AppView: plugin_settings (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    /// Settings → 第三方插件：restricted mode switch, discovered plugins
    /// with enable/approve/uninstall, per-plugin Schema settings.
    pub(crate) fn community_plugins_page(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let trust = self.plugins.trust_store.trust_for(&self.core.index.root);
        let mut page = div().flex().flex_col();

        // Restricted mode row.
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(24.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(c(t.text))
                                        .child("信任此 Vault 的第三方插件"),
                                )
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(rgb(if trust.trusted {
                                            0x4caf7d
                                        } else {
                                            0xe8a13a
                                        })
                                        .opacity(0.18))
                                        .text_size(px(11.))
                                        .text_color(c(if trust.trusted {
                                            0x4caf7d
                                        } else {
                                            0xe8a13a
                                        }))
                                        .child(if trust.trusted {
                                            "已信任"
                                        } else {
                                            "受限模式"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(
                                    "关闭时（受限模式）不运行任何第三方插件代码。信任开关保存在 Vault 之外，Vault 不能自行开启；每个插件启用时还需逐项批准权限。",
                                ),
                        ),
                )
                .child(self.plugin_toggle(
                    "vault-trust-toggle".into(),
                    trust.trusted,
                    cx,
                    move |this, _cx| {
                        let root = this.core.index.root.clone();
                        let now = this.plugins.trust_store.trust_for(&root).trusted;
                        this.plugins.trust_store.set_trusted(&root, !now);
                        this.reload_plugins();
                        this.core.status_msg = if !now {
                            "已信任此 Vault，插件按审批状态加载".into()
                        } else {
                            "已进入受限模式，第三方插件已停用".into()
                        };
                    },
                )),
        );

        // Market + developer rows (P5).
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(c(t.text))
                                .child("插件市场"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(
                                    "浏览/搜索/安装插件：下载后验签（Ed25519）与静态校验，安装默认不启用。注册表 URL 可在下方修改，离线时显示内置示例目录。",
                                ),
                        ),
                )
                .child(self.small_button(
                    "open-market".into(),
                    "浏览市场",
                    true,
                    cx,
                    |this, _cx| this.open_market(),
                )),
        );
        page = page.child(
            self.setting_row(
                "注册表 URL",
                "市场 catalog JSON 地址。留空则只用内置示例目录。",
                self.text_field_control(
                    TextField::RegistryUrl,
                    &self.core.settings.market_registry_url.clone(),
                    "https://…/registry.json",
                    cx,
                )
                .into_any_element(),
            ),
        );
        // GitHub Release 直接安装（Obsidian 式，安全管线与市场一致）。
        page = page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(c(t.text))
                        .child("从 GitHub 安装"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(t.text_muted))
                        .child(
                            "输入 owner/repo 或 GitHub 仓库 URL，从 Release 安装 TSX 插件（资产 manifest.json + main.tsx，或 .obnote-plugin 包）。下载后验签/吊销/apiVersion 校验与市场一致，确认页可审计源码，安装默认不启用。",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.text_field_control(
                            TextField::GithubRepo,
                            &self.plugins.market.github_repo.clone(),
                            "owner/repo",
                            cx,
                        ))
                        .child(self.text_field_control(
                            TextField::GithubTag,
                            &self.plugins.market.github_tag.clone(),
                            "tag（留空=latest）",
                            cx,
                        ))
                        .child(self.small_button(
                            "github-install".into(),
                            if self.plugins.market.busy { "拉取中…" } else { "安装" },
                            true,
                            cx,
                            |this, _cx| {
                                if !this.plugins.market.busy {
                                    this.github_install_start();
                                }
                            },
                        ))
                        .child(self.small_button(
                            "github-check-updates".into(),
                            "检查更新",
                            false,
                            cx,
                            |this, _cx| {
                                if !this.plugins.market.busy {
                                    this.github_check_updates();
                                }
                            },
                        )),
                )
                .when_some(self.plugins.market.github_message.clone(), |d, message| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(message),
                    )
                })
                .children(self.plugins.market.github_updates.clone().into_iter().map(
                    |(plugin_id, tag)| {
                        let pid = plugin_id.clone();
                        let tag_label = tag.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .text_color(c(t.text))
                                    .child(format!("{plugin_id} 有新版本 {tag_label}")),
                            )
                            .child(self.small_button(
                                format!("github-update-{plugin_id}"),
                                "更新",
                                true,
                                cx,
                                move |this, _cx| {
                                    this.github_update_plugin(&pid, &tag);
                                },
                            ))
                    },
                )),
        );
        page = page.child(
            self.setting_row(
                "开发者热重载",
                "监听已启用插件目录变化并自动重载；改坏时保留旧版运行并报错。插件日志见本页底部。",
                self.toggle_control("hot-reload", self.core.settings.plugin_dev_hot_reload, cx)
                    .into_any_element(),
            ),
        );

        if self.plugins.discovered_plugins.is_empty() {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .py(px(48.))
                    .child(icon("puzzle", 40., c(t.text_faint)))
                    .child(
                        div()
                            .text_size(px(15.))
                            .text_color(c(t.text_muted))
                            .child("尚未安装第三方插件"),
                    )
                    .child(
                        div()
                            .max_w(px(440.))
                            .text_size(px(self.ui_fs()))
                            .line_height(px(20.))
                            .text_color(c(t.text_faint))
                            .child(
                                "TSX 是唯一公开插件轨道：从市场/GitHub 安装 TSX 源码包，或把插件放进 Vault 的 .obnote/plugins/<id>/（manifest.json + main.tsx），或先安装内置示例插件。",
                            ),
                    )
                    .child(self.small_button(
                        "install-example".into(),
                        "安装示例插件（字数统计）",
                        true,
                        cx,
                        |this, _cx| {
                            this.install_example_plugin();
                            this.reload_plugins();
                        },
                    )),
            );
            page = page.child(self.plugin_logs_section(cx));
            return page;
        }

        for entry in self.plugins.discovered_plugins.clone() {
            let pid = entry.id().to_string();
            let enabled = self
                .core
                .settings
                .enabled_plugins
                .iter()
                .any(|id| id == &pid);
            let loaded = self.plugins.loaded_plugins.contains_key(&pid);
            let broken = entry.error.is_some();
            let (name, meta, desc, permissions) = match &entry.manifest {
                Some(m) => (
                    m.name.clone(),
                    format!(
                        "v{} · {}{}",
                        m.version,
                        m.kind.label(),
                        if m.author.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", m.author)
                        }
                    ),
                    m.description.clone(),
                    m.permissions.clone(),
                ),
                None => (
                    entry.folder.clone(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                ),
            };
            let unapproved = entry.manifest.as_ref().map(|m| {
                if plugin_host::needs_approval(m, &trust) {
                    plugin_host::pending_permissions(m, &trust)
                } else {
                    Vec::new()
                }
            });
            let scope_pending = entry
                .manifest
                .as_ref()
                .map(|m| {
                    plugin_host::needs_approval(m, &trust)
                        && plugin_host::pending_permissions(m, &trust).is_empty()
                })
                .unwrap_or(false);
            let status = if broken {
                ("无法加载", 0xe06a5a)
            } else if loaded {
                ("运行中", 0x4caf7d)
            } else if !trust.trusted {
                ("受限模式未运行", 0xe8a13a)
            } else if enabled
                && (unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false) || scope_pending)
            {
                ("待权限审批", 0xe8a13a)
            } else if enabled {
                ("已启用未加载", 0xe8a13a)
            } else {
                ("未启用", t.text_faint)
            };

            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(14.))
                .border_b_1()
                .border_color(c(t.border))
                .when(broken, |d| d.opacity(0.55));
            // Header row: icon, name/meta, status, toggle.
            let pid_toggle = pid.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon("puzzle", 18., c(t.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_faint))
                                    .child(meta),
                            )
                            .child(
                                div()
                                    .px(px(7.))
                                    .py(px(1.))
                                    .rounded_full()
                                    .bg(rgb(status.1).opacity(0.16))
                                    .text_size(px(11.))
                                    .text_color(c(status.1))
                                    .child(status.0),
                            ),
                    )
                    .when(!broken, |d| {
                        d.child(self.plugin_toggle(
                            format!("plugin-toggle-{pid}"),
                            enabled,
                            cx,
                            move |this, _cx| {
                                let now = this
                                    .core
                                    .settings
                                    .enabled_plugins
                                    .iter()
                                    .any(|id| id == &pid_toggle);
                                this.set_plugin_enabled(&pid_toggle, !now);
                            },
                        ))
                    }),
            );
            if !desc.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(t.text_muted))
                        .child(desc),
                );
            }
            if let Some(err) = &entry.error {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(0xe06a5a))
                        .child(err.clone()),
                );
            }
            if let Some(err) = self.plugins.plugin_errors.get(&pid) {
                if !broken {
                    card = card.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(0xe06a5a))
                            .child(err.clone()),
                    );
                }
            }
            // Revoked installed plugin: red warning + one-click disable.
            // Never auto-disabled (stale revocation data must not
            // kill a working plugin); the user decides.
            if let Some(revoked) = entry
                .manifest
                .as_ref()
                .and_then(|m| self.revocation(&pid, &m.version).cloned())
            {
                let pid_disable = pid.clone();
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe06a5a).opacity(0.12))
                        .border_1()
                        .border_color(c(0xe06a5a))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(0xe06a5a))
                                .child(if revoked.reason.is_empty() {
                                    "⛔ 此已安装版本已被市场吊销，建议立即禁用。".to_string()
                                } else {
                                    format!(
                                        "⛔ 此已安装版本已被市场吊销：{}。建议立即禁用。",
                                        revoked.reason
                                    )
                                }),
                        )
                        .when(enabled, |d| {
                            d.child(self.small_button(
                                format!("plugin-disable-revoked-{pid}"),
                                "一键禁用",
                                true,
                                cx,
                                move |this, _cx| {
                                    this.set_plugin_enabled(&pid_disable, false);
                                    this.core.status_msg =
                                        format!("已禁用被吊销插件 {pid_disable}");
                                },
                            ))
                        }),
                );
            }
            if !permissions.is_empty() {
                // Per-item grants once anything was approved/revoked:
                // each permission can be revoked/restored on its own;
                // the plugin keeps running, denied calls fail per-call.
                let approved = trust.approvals.get(&pid).cloned().unwrap_or_default();
                let revoked_perms = trust.revoked.get(&pid).cloned().unwrap_or_default();
                if approved.is_empty() && revoked_perms.is_empty() {
                    let mut chips = div().flex().flex_wrap().gap(px(6.)).items_center().child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child("权限（启用时逐项审批）"),
                    );
                    for perm in &permissions {
                        chips = chips.child(
                            div()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(c(t.bg_hover))
                                .border_1()
                                .border_color(c(t.border))
                                .text_size(px(11.))
                                .text_color(c(t.text_muted))
                                .child(format!("{} · {}", perm.as_str(), perm.describe().0)),
                        );
                    }
                    card = card.child(chips);
                } else {
                    let mut rows = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(c(t.bg_secondary))
                        .border_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text_faint))
                                .child("权限逐项管理（撤销后该项调用立即被拒，插件其余功能继续）"),
                        );
                    for perm in &permissions {
                        let perm = *perm;
                        let dangerous = matches!(
                            perm,
                            plugin::Permission::VaultWrite
                                | plugin::Permission::Network
                                | plugin::Permission::Clipboard
                        );
                        let (state_label, state_color) = if approved.contains(&perm) {
                            ("已批准", 0x4caf7d)
                        } else if revoked_perms.contains(&perm) {
                            ("已撤销", 0xe06a5a)
                        } else {
                            ("待审批", 0xe8a13a)
                        };
                        let pid_row = pid.clone();
                        let pid_row2 = pid.clone();
                        let is_approved = approved.contains(&perm);
                        let is_revoked = revoked_perms.contains(&perm);
                        rows = rows.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(12.))
                                        .text_color(c(if dangerous { 0xe06a5a } else { t.text }))
                                        .child(format!(
                                            "{} · {}{}",
                                            perm.as_str(),
                                            perm.describe().0,
                                            if dangerous { "（高风险）" } else { "" }
                                        )),
                                )
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(rgb(state_color).opacity(0.16))
                                        .text_size(px(11.))
                                        .text_color(c(state_color))
                                        .child(state_label),
                                )
                                .when(is_approved, |d| {
                                    d.child(self.small_button(
                                        format!("perm-revoke-{pid}-{}", perm.as_str()),
                                        "撤销",
                                        false,
                                        cx,
                                        move |this, _cx| {
                                            let root = this.core.index.root.clone();
                                            this.plugins
                                                .trust_store
                                                .revoke_permission(&root, &pid_row, perm);
                                            this.core.status_msg = format!(
                                                "已撤销 {pid_row} 的 {} 权限",
                                                perm.as_str()
                                            );
                                            this.reload_plugins();
                                        },
                                    ))
                                })
                                .when(is_revoked, |d| {
                                    d.child(self.small_button(
                                        format!("perm-restore-{pid}-{}", perm.as_str()),
                                        "恢复批准",
                                        false,
                                        cx,
                                        move |this, _cx| {
                                            let root = this.core.index.root.clone();
                                            this.plugins
                                                .trust_store
                                                .restore_permission(&root, &pid_row2, perm);
                                            this.core.status_msg = format!(
                                                "已恢复 {pid_row2} 的 {} 权限",
                                                perm.as_str()
                                            );
                                            this.reload_plugins();
                                        },
                                    ))
                                }),
                        );
                        // Network scope narrowing rows under the
                        // network permission.
                        if perm == plugin::Permission::Network && is_approved {
                            if let Some(m) = &entry.manifest {
                                let ceiling = plugin_host::NetworkScope::of(m);
                                let scope = trust
                                    .network_scopes
                                    .get(&pid)
                                    .cloned()
                                    .unwrap_or_else(|| ceiling.clone());
                                for domain in &ceiling.domains {
                                    let domain = domain.clone();
                                    let active = scope.domains.contains(&domain);
                                    let manifest_scope = m.clone();
                                    let scope_now = scope.clone();
                                    rows = rows.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .pl(px(16.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.))
                                                    .text_size(px(11.))
                                                    .text_color(c(t.text_muted))
                                                    .child(format!(
                                                        "域名 {domain}{}",
                                                        if active {
                                                            ""
                                                        } else {
                                                            "（已收窄移除）"
                                                        }
                                                    )),
                                            )
                                            .child(self.small_button(
                                                format!("net-domain-{pid}-{domain}"),
                                                if active { "移除" } else { "恢复" },
                                                false,
                                                cx,
                                                move |this, _cx| {
                                                    let mut next = scope_now.clone();
                                                    if active {
                                                        next.domains.retain(|d| d != &domain);
                                                    } else if !next.domains.contains(&domain) {
                                                        next.domains.push(domain.clone());
                                                    }
                                                    let root = this.core.index.root.clone();
                                                    this.plugins.trust_store.set_network_scope(
                                                        &root,
                                                        &manifest_scope,
                                                        next,
                                                    );
                                                    this.reload_plugins();
                                                },
                                            )),
                                    );
                                }
                                if ceiling.allow_local {
                                    let manifest_scope = m.clone();
                                    let scope_now = scope.clone();
                                    rows = rows.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .pl(px(16.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.))
                                                    .text_size(px(11.))
                                                    .text_color(c(0xe06a5a))
                                                    .child(format!(
                                                        "本机网络访问（高风险）{}",
                                                        if scope.allow_local {
                                                            ""
                                                        } else {
                                                            "（已收窄关闭）"
                                                        }
                                                    )),
                                            )
                                            .child(self.small_button(
                                                format!("net-local-{pid}"),
                                                if scope.allow_local {
                                                    "关闭"
                                                } else {
                                                    "恢复"
                                                },
                                                false,
                                                cx,
                                                move |this, _cx| {
                                                    let mut next = scope_now.clone();
                                                    next.allow_local = !next.allow_local;
                                                    let root = this.core.index.root.clone();
                                                    this.plugins.trust_store.set_network_scope(
                                                        &root,
                                                        &manifest_scope,
                                                        next,
                                                    );
                                                    this.reload_plugins();
                                                },
                                            )),
                                    );
                                }
                            }
                        }
                    }
                    card = card.child(rows);
                }
            }
            // Actions row.
            let mut actions = div().flex().gap(px(8.)).items_center();
            if enabled
                && !loaded
                && (unapproved.as_ref().map(|u| !u.is_empty()).unwrap_or(false) || scope_pending)
            {
                let pid_approve = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-approve-{pid}"),
                    "审批权限",
                    true,
                    cx,
                    move |this, _cx| {
                        this.plugins.approval_pending = Some(pid_approve.clone());
                    },
                ));
            }
            if market::has_backup(&self.core.index.root, &pid) {
                let pid_rollback = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-rollback-{pid}"),
                    "回滚旧版",
                    false,
                    cx,
                    move |this, _cx| {
                        match market::rollback(&this.core.index.root, &pid_rollback) {
                            Ok(version) => {
                                this.core.status_msg =
                                    format!("插件 {pid_rollback} 已回滚到 v{version}");
                            }
                            Err(err) => this.core.status_msg = err,
                        }
                        this.reload_plugins();
                        this.snapshot_plugin_mtimes();
                    },
                ));
            }
            if self.plugins.uninstall_pending.as_deref() == Some(pid.as_str()) {
                let pid_keep = pid.clone();
                let pid_delete = pid.clone();
                actions = actions
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(0xe06a5a))
                            .child("卸载并如何处理插件数据与密钥？"),
                    )
                    .child(self.small_button(
                        format!("plugin-uninstall-keep-{pid}"),
                        "保留数据与密钥卸载",
                        true,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_keep, true),
                    ))
                    .child(self.small_button(
                        format!("plugin-uninstall-delete-{pid}"),
                        "删除数据与密钥卸载",
                        false,
                        cx,
                        move |this, _cx| this.uninstall_plugin(&pid_delete, false),
                    ))
                    .child(self.small_button(
                        format!("plugin-uninstall-cancel-{pid}"),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.plugins.uninstall_pending = None,
                    ));
            } else {
                let pid_uninstall = pid.clone();
                actions = actions.child(self.small_button(
                    format!("plugin-uninstall-{pid}"),
                    "卸载",
                    false,
                    cx,
                    move |this, _cx| {
                        this.plugins.uninstall_pending = Some(pid_uninstall.clone());
                    },
                ));
            }
            card = card.child(actions);
            // Plugin's own settings (Schema) when loaded.
            if loaded
                && entry
                    .manifest
                    .as_ref()
                    .map(|m| m.contributes.settings_page)
                    .unwrap_or(false)
            {
                if let Some(schema) = self.plugins.plugin_settings_cache.get(&pid) {
                    let handler = self.plugin_event_handler(&pid, "__settings", cx);
                    card = card.child(
                        div()
                            .mt(px(4.))
                            .p(px(12.))
                            .rounded(px(8.))
                            .bg(c(t.bg_secondary))
                            .border_1()
                            .border_color(c(t.border))
                            .child(schema_ui::render_schema(
                                &self.localize_schema(&pid, schema),
                                &self.schema_theme(),
                                &self.plugins.plugin_input,
                                &handler,
                                schema_ui::SchemaScope {
                                    plugin: &pid,
                                    view: "__settings",
                                },
                            )),
                    );
                }
            }

            // Network scope + schedules + permission usage log.
            if let Some(m) = &entry.manifest {
                if m.permissions.contains(&plugin::Permission::Network) {
                    let scope = if m.network_domains.is_empty() {
                        "网络范围：任意公网域名（禁内网）".to_string()
                    } else {
                        format!("网络范围：仅 {}", m.network_domains.join("、"))
                    };
                    let scope = if m.allow_local_network {
                        format!("{scope} · 含本机网络")
                    } else {
                        scope
                    };
                    card = card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(t.text_faint))
                            .child(scope),
                    );
                }
                for sched in &m.contributes.schedules {
                    let key = format!("{pid}:{}", sched.id);
                    let paused = self.core.settings.paused_schedules.contains(&key);
                    let next_text = if paused {
                        "已暂停".to_string()
                    } else if let Some(next) = self.plugins.schedule_next.get(&key) {
                        format!("下次 {}", format_unix_local(*next))
                    } else {
                        "等待调度".to_string()
                    };
                    let key_toggle = key.clone();
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("clock", 13., c(t.text_faint)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_muted))
                                    .child(format!(
                                        "定时「{}」（{}）· {}",
                                        sched.title, sched.spec, next_text
                                    )),
                            )
                            .child(self.small_button(
                                format!("sched-toggle-{key}"),
                                if paused { "恢复" } else { "暂停" },
                                false,
                                cx,
                                move |this, _cx| {
                                    if this.core.settings.paused_schedules.contains(&key_toggle) {
                                        this.core
                                            .settings
                                            .paused_schedules
                                            .retain(|k| k != &key_toggle);
                                        this.plugins.schedule_next.remove(&key_toggle);
                                    } else {
                                        this.core
                                            .settings
                                            .paused_schedules
                                            .push(key_toggle.clone());
                                    }
                                    this.persist_settings();
                                },
                            )),
                    );
                }
            }
            let usage = self.plugins.plugin_usage.recent(&pid, 8);
            if !usage.is_empty() {
                let mut log = div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text_faint))
                            .child("权限使用日志（最近）"),
                    );
                for entry_log in usage {
                    log = log.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .text_size(px(11.))
                            .child(
                                div()
                                    .text_color(c(t.text_faint))
                                    .child(format_unix_local(entry_log.unix_secs)),
                            )
                            .child(
                                div()
                                    .text_color(c(if entry_log.ok { 0x4caf7d } else { 0xe06a5a }))
                                    .child(if entry_log.ok { "✓" } else { "✗" }),
                            )
                            .child(
                                div()
                                    .text_color(c(t.text_muted))
                                    .child(format!("{} · {}", entry_log.method, entry_log.detail)),
                            ),
                    );
                }
                card = card.child(log);
            }
            page = page.child(card);
        }

        if !self.plugins.author_trust.authors().is_empty() {
            let mut authors = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .py(px(14.))
                .border_t_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child("已信任的插件作者"),
                );
            for author in self.plugins.author_trust.authors().to_vec() {
                let key = author.public_key.clone();
                authors = authors.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(format!(
                                    "{} · 指纹 {}",
                                    if author.name.is_empty() {
                                        "（未命名作者）"
                                    } else {
                                        &author.name
                                    },
                                    market::fingerprint(&author.public_key)
                                )),
                        )
                        .child(self.small_button(
                            format!("revoke-author-{}", &key[..8.min(key.len())]),
                            "撤销信任",
                            false,
                            cx,
                            move |this, _cx| {
                                this.plugins.author_trust.revoke(&key);
                                this.core.status_msg = "已撤销该作者信任".into();
                            },
                        )),
                );
            }
            page = page.child(authors);
        }
        page = page.child(self.plugin_logs_section(cx));
        // Install example affordance when it is not present yet.
        if !self
            .plugins
            .discovered_plugins
            .iter()
            .any(|d| d.id() == "word-stats")
        {
            page = page.child(div().py(px(14.)).child(self.small_button(
                "install-example".into(),
                "安装示例插件（字数统计）",
                false,
                cx,
                |this, _cx| {
                    this.install_example_plugin();
                    this.reload_plugins();
                },
            )));
        }
        page
    }

    /// Permission approval modal (shown when enabling a plugin whose
    /// declared permissions are not yet approved).
    pub(crate) fn render_approval_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pid = self.plugins.approval_pending.clone()?;
        let entry = self
            .plugins
            .discovered_plugins
            .iter()
            .find(|d| d.id() == pid)?;
        let manifest = entry.manifest.clone()?;
        let t = self.theme();
        let trust = self.plugins.trust_store.trust_for(&self.core.index.root);
        let mut rows = div().flex().flex_col().gap(px(10.));
        if manifest.permissions.is_empty() {
            rows = rows.child(
                div()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child("此插件不请求任何敏感权限。"),
            );
        }
        for perm in &manifest.permissions {
            let (label, desc) = perm.describe();
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("check", 16., c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(self.ui_fs()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(t.text))
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(c(t.text_faint))
                                            .child(perm.as_str()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_muted))
                                    .child(desc),
                            ),
                    ),
            );
        }
        // Network scope: exact domains the approval binds to.
        if manifest.permissions.contains(&plugin::Permission::Network) {
            let scope_text = if manifest.network_domains.is_empty() {
                "网络范围：任意公网域名（HTTPS，仍禁止内网/localhost，限 1MB/10s/60 次每分钟）"
                    .to_string()
            } else {
                format!(
                    "网络范围：仅 {}（HTTPS，禁止内网，限 1MB/10s/60 次每分钟）",
                    manifest.network_domains.join("、")
                )
            };
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("globe", 16., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(scope_text),
                    ),
            );
            if manifest.allow_local_network {
                rows = rows.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(icon("triangle-alert", 16., c(0xe06a5a)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(0xe06a5a))
                                .child(
                                    "警告：请求访问本机网络（localhost/127.0.0.1 任意端口，含 HTTP）。仅当你信任它连接本地服务时批准。",
                                ),
                        ),
                );
            }
        }
        if !manifest.contributes.events.is_empty() || !manifest.contributes.schedules.is_empty() {
            let mut parts = Vec::new();
            if !manifest.contributes.events.is_empty() {
                parts.push(format!(
                    "订阅事件：{}",
                    manifest.contributes.events.join("、")
                ));
            }
            for sched in &manifest.contributes.schedules {
                parts.push(format!(
                    "定时任务「{}」（{}，仅应用运行期）",
                    sched.title, sched.spec
                ));
            }
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(icon("clock", 16., c(t.accent)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(c(t.text_muted))
                            .child(parts.join("；")),
                    ),
            );
        }
        // Contribution surface the approval enables: snippets
        // (editor writes), keybindings, when-scoped items,
        // localization tables.
        {
            let mut parts = Vec::new();
            if !manifest.contributes.snippets.is_empty() {
                let triggers: Vec<&str> = manifest
                    .contributes
                    .snippets
                    .iter()
                    .map(|s| s.trigger.as_str())
                    .collect();
                parts.push(format!(
                    "文本片段 {} 个（触发词 {}，选中即插入当前笔记）",
                    triggers.len(),
                    triggers.join("、")
                ));
            }
            if !manifest.contributes.keybindings.is_empty() {
                let keys: Vec<String> = manifest
                    .contributes
                    .keybindings
                    .iter()
                    .map(|k| match &k.when {
                        Some(when) => format!("{}（when: {when}）", k.key),
                        None => k.key.clone(),
                    })
                    .collect();
                parts.push(format!(
                    "快捷键建议 {}（不抢占已有绑定，可在设置中改）",
                    keys.join("、")
                ));
            }
            if !manifest.contributes.localizations.is_empty() {
                let langs: Vec<&str> = manifest
                    .contributes
                    .localizations
                    .keys()
                    .map(|k| k.as_str())
                    .collect();
                parts.push(format!("界面字符串表：{}", langs.join("、")));
            }
            if !parts.is_empty() {
                rows = rows.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(icon("scissors", 16., c(t.accent)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(c(t.text_muted))
                                .child(parts.join("；")),
                        ),
                );
            }
        }
        let pid_approve = pid.clone();
        let modal = overlay_panel(cx)
            .id("approval-modal")
            .w(px(460.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.))
            .rounded(px(12.))
            .bg(c(t.modal_bg))
            .border_1()
            .border_color(c(t.modal_border))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon("puzzle", 22., c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text))
                                    .child(format!("启用插件「{}」？", manifest.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(t.text_faint))
                                    .child(format!(
                                        "{} · v{}{}",
                                        manifest.id,
                                        manifest.version,
                                        if manifest.author.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · {}", manifest.author)
                                        }
                                    )),
                            ),
                    ),
            )
            .when(!manifest.description.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .line_height(px(19.))
                        .text_color(c(t.text_muted))
                        .child(manifest.description.clone()),
                )
            })
            .child(
                div()
                    .text_size(px(self.ui_fs()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child("它请求以下权限，宿主会在每次调用时复检："),
            )
            .child(rows)
            .when(!trust.trusted, |d| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .bg(rgb(0xe8a13a).opacity(0.12))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c(0xe8a13a))
                        .child(
                            "当前 Vault 处于受限模式：批准权限后仍需在设置页打开「信任此 Vault」插件才会运行。",
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(self.small_button(
                        "approval-cancel".into(),
                        "取消",
                        false,
                        cx,
                        |this, _cx| this.plugins.approval_pending = None,
                    ))
                    .child(self.small_button(
                        "approval-confirm".into(),
                        "批准并启用",
                        true,
                        cx,
                        move |this, _cx| this.approve_plugin(&pid_approve),
                    )),
            );
        Some(
            overlay_scrim("approval-scrim")
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.plugins.approval_pending = None;
                        cx.notify();
                    }),
                )
                .child(modal)
                .into_any_element(),
        )
    }

    pub(crate) fn render_settings(
        &self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let (modal_w, modal_h) = settings::clamp_modal_size(
            self.prefs.settings_modal_w,
            self.prefs.settings_modal_h,
            win_w,
            win_h,
        );
        let modal_pos = settings::modal_pos(
            self.prefs.settings_modal_pos,
            modal_w,
            modal_h,
            win_w,
            win_h,
        );
        let nav_item = |label: &'static str,
                        icon_name: &'static str,
                        page: SettingsPage,
                        cx: &mut Context<Self>| {
            let selected = self.prefs.settings_page == page;
            div()
                .id(SharedString::from(format!("settings-nav-{label}")))
                .flex()
                .items_center()
                .gap(px(9.))
                .px(px(12.))
                .py(px(7.))
                .rounded(px(6.))
                .when(selected, |d| d.bg(c(t.bg_active)))
                .hover(|s| s.bg(c(t.bg_hover)))
                .child(icon(
                    icon_name,
                    16.,
                    c(if selected { t.accent } else { t.text_muted }),
                ))
                .child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .text_color(c(if selected { t.text } else { t.text_muted }))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.prefs.settings_page = page;
                    this.edit.editing_field = None;
                    if page == SettingsPage::CommunityPlugins {
                        this.reload_plugins();
                        let loaded: Vec<String> =
                            this.plugins.loaded_plugins.keys().cloned().collect();
                        for pid in loaded {
                            this.refresh_plugin_settings(&pid);
                        }
                    }
                    cx.notify();
                }))
        };
        let nav_header = |label: &'static str| {
            div()
                .px(px(12.))
                .pt(px(16.))
                .pb(px(6.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(t.text_faint))
                .child(label)
        };
        let nav = div()
            .w(px(220.))
            .flex_none()
            .flex()
            .flex_col()
            .px(px(10.))
            .pb(px(16.))
            .bg(c(t.bg_secondary))
            // GPUI overflow_hidden clips rectangular, not rounded:
            // the nav column must round its own left corners or its
            // square background pokes past the modal radius.
            .rounded_tl(px(11.))
            .rounded_bl(px(11.))
            .border_r_1()
            .border_color(c(t.border))
            .child(modal_drag_zone(
                nav_header("选项").id("settings-drag-nav"),
                ModalKind::Settings,
                modal_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
                cx,
            ))
            .child(nav_item("编辑器", "type", SettingsPage::Editor, cx))
            .child(nav_item("文件与链接", "link", SettingsPage::FilesLinks, cx))
            .child(nav_item("外观", "palette", SettingsPage::Appearance, cx))
            .child(nav_item("快捷键", "keyboard", SettingsPage::Hotkeys, cx))
            .child(nav_item("AI", "sparkles", SettingsPage::Ai, cx))
            .child(nav_item("MCP", "plug", SettingsPage::Mcp, cx))
            .child(nav_header("插件"))
            .child(nav_item(
                "核心插件",
                "sliders",
                SettingsPage::CorePlugins,
                cx,
            ))
            .child(nav_item(
                "第三方插件",
                "puzzle",
                SettingsPage::CommunityPlugins,
                cx,
            ))
            .child(modal_drag_zone(
                div().id("settings-drag-nav-blank").flex_1(),
                ModalKind::Settings,
                modal_pos,
                modal_w,
                modal_h,
                win_w,
                win_h,
                cx,
            ))
            .child(nav_item("关于", "info", SettingsPage::About, cx));

        let (title, content) = self.settings_page_content(modal_w, win_w, cx);
        let right = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .bg(c(t.modal_bg))
            .rounded_tr(px(11.))
            .rounded_br(px(11.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(32.))
                    .pt(px(24.))
                    .pb(px(4.))
                    .child(modal_drag_zone(
                        div()
                            .id("settings-drag-title")
                            .flex_1()
                            .py(px(4.))
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(title),
                        ModalKind::Settings,
                        modal_pos,
                        modal_w,
                        modal_h,
                        win_w,
                        win_h,
                        cx,
                    ))
                    .child(
                        icon_button(&t, "settings-close", "x", false, "关闭设置 (Esc)")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prefs.settings_open = false;
                                this.edit.editing_field = None;
                                this.prefs.hotkey_recording = None;
                                this.persist_settings();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                self.scroll_wrap(
                    "settings",
                    &self.prefs.settings_scroll.clone(),
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&self.prefs.settings_scroll)
                        .px(px(32.))
                        .pb(px(28.))
                        .child(content)
                        .into_any_element(),
                    cx,
                ),
            );

        modal_drag_surface(
            overlay_scrim("settings-scrim")
                .bg(rgb(0x000000).opacity(t.scrim))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.prefs.settings_open = false;
                        this.edit.editing_field = None;
                        this.persist_settings();
                        cx.notify();
                    }),
                ),
            cx,
        )
        .child(modal_drag_surface(
            overlay_panel(cx)
                .id("settings-modal")
                .absolute()
                .left(px(modal_pos.0))
                .top(px(modal_pos.1))
                .w(px(modal_w))
                .h(px(modal_h))
                .flex()
                .rounded(px(12.))
                .overflow_hidden()
                .bg(c(t.modal_bg))
                .border_1()
                .border_color(c(t.modal_border))
                .shadow_lg()
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                .child(nav)
                .child(right)
                .child(modal_resize_handle(
                    ModalKind::Settings,
                    modal_w,
                    modal_h,
                    modal_pos,
                    &t,
                    cx,
                )),
            cx,
        ))
    }
}
