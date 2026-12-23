//! Plugin contribution registry (S0).
//!
//! Every feature — core or third-party — contributes UI through the same
//! registry: ribbon icons, commands (command palette), and status bar items.
//! In S0 plugins are compiled-in Rust implementing [`CorePlugin`]. The
//! registry shape is the contract a future WASM plugin host will fill:
//! a manifest plus the same three contribution kinds, gated by capabilities
//! the user approves at install time. No JS/WASM sandbox exists yet.

#[derive(Debug, Clone)]
pub struct PluginManifest {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
}

/// What running a command does. S0 keeps this a closed enum; a sandboxed
/// plugin host will replace it with capability-checked host calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    OpenGraph,
    NewNote,
    OpenDailyNote,
    ToggleLeftSidebar,
    ToggleRightSidebar,
    ToggleEditMode,
    OpenQuickSwitcher,
    SplitRight,
    SplitDown,
    CloseSplit,
    OpenSettings,
    /// Contributed by the example plugin: append an inspiration callout.
    InsertInspiration,
}

#[derive(Debug, Clone)]
pub struct RibbonItem {
    pub plugin_id: &'static str,
    pub icon: &'static str,
    pub tooltip: &'static str,
    pub action: CommandAction,
}

#[derive(Debug, Clone)]
pub struct CommandDef {
    pub plugin_id: &'static str,
    pub id: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
    pub action: CommandAction,
}

#[derive(Debug, Clone)]
pub struct StatusItem {
    pub plugin_id: &'static str,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Registry {
    pub plugins: Vec<PluginManifest>,
    pub ribbon: Vec<RibbonItem>,
    pub commands: Vec<CommandDef>,
    pub status: Vec<StatusItem>,
}

impl Registry {
    pub fn add_ribbon(&mut self, item: RibbonItem) {
        self.ribbon.push(item);
    }
    pub fn add_command(&mut self, cmd: CommandDef) {
        self.commands.push(cmd);
    }
    pub fn add_status(&mut self, item: StatusItem) {
        self.status.push(item);
    }
}

pub trait CorePlugin {
    fn manifest(&self) -> PluginManifest;
    fn register(&self, registry: &mut Registry);
}

/// Built-in workspace commands, registered through the same path as plugins
/// so the command palette has a single source of truth.
pub struct CoreCommands;

impl CorePlugin for CoreCommands {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "core",
            name: "核心功能",
            version: "0.1.0",
            description: "工作区、图谱、日记等内置命令",
        }
    }

    fn register(&self, r: &mut Registry) {
        let cmds = [
            ("open-graph", "打开图谱", "Graph view", CommandAction::OpenGraph),
            ("new-note", "新建笔记", "Create new note", CommandAction::NewNote),
            ("daily-note", "打开今日日记", "Daily note", CommandAction::OpenDailyNote),
            ("toggle-left", "切换左侧边栏", "Toggle left sidebar", CommandAction::ToggleLeftSidebar),
            ("toggle-right", "切换右侧边栏", "Toggle right sidebar", CommandAction::ToggleRightSidebar),
            ("toggle-edit", "切换编辑模式", "Toggle edit mode", CommandAction::ToggleEditMode),
            ("quick-switcher", "快速切换笔记", "Quick switcher", CommandAction::OpenQuickSwitcher),
            ("split-right", "向右分屏", "Split right", CommandAction::SplitRight),
            ("split-down", "向下分屏", "Split down", CommandAction::SplitDown),
            ("close-split", "关闭当前分屏", "Close current split", CommandAction::CloseSplit),
            ("open-settings", "打开设置", "Open settings", CommandAction::OpenSettings),
        ];
        for (id, title, hint, action) in cmds {
            r.add_command(CommandDef {
                plugin_id: "core",
                id,
                title,
                hint,
                action,
            });
        }
    }
}

/// Example third-party-style plugin proving all three contribution points:
/// a ribbon icon, a command, and a status bar item.
pub struct InspirationPlugin;

impl CorePlugin for InspirationPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest {
            id: "inspiration",
            name: "灵感卡片",
            version: "0.1.0",
            description: "示例插件：一键插入灵感 callout",
        }
    }

    fn register(&self, r: &mut Registry) {
        r.add_ribbon(RibbonItem {
            plugin_id: "inspiration",
            icon: "sparkles",
            tooltip: "插入灵感卡片",
            action: CommandAction::InsertInspiration,
        });
        r.add_command(CommandDef {
            plugin_id: "inspiration",
            id: "insert-inspiration",
            title: "插入灵感卡片",
            hint: "灵感卡片插件",
            action: CommandAction::InsertInspiration,
        });
        r.add_status(StatusItem {
            plugin_id: "inspiration",
            text: "灵感插件已启用".to_string(),
        });
    }
}

/// Which optional plugins are enabled (from settings). Disabled plugins
/// contribute nothing: no ribbon icon, no command, no status item.
#[derive(Debug, Clone, Copy)]
pub struct PluginOptions {
    pub inspiration: bool,
    pub graph: bool,
    pub daily: bool,
}

impl Default for PluginOptions {
    fn default() -> Self {
        PluginOptions { inspiration: true, graph: true, daily: true }
    }
}

pub fn build_registry() -> Registry {
    build_registry_with(PluginOptions::default())
}

pub fn build_registry_with(opts: PluginOptions) -> Registry {
    let mut registry = Registry::default();
    registry.plugins.push(CoreCommands.manifest());
    CoreCommands.register(&mut registry);
    // Core-plugin toggles remove their commands from the palette.
    if !opts.graph {
        registry.commands.retain(|c| c.action != CommandAction::OpenGraph);
    }
    if !opts.daily {
        registry.commands.retain(|c| c.action != CommandAction::OpenDailyNote);
    }
    if opts.inspiration {
        registry.plugins.push(InspirationPlugin.manifest());
        InspirationPlugin.register(&mut registry);
    }
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_plugin_contributes_all_three_points() {
        let r = build_registry();
        assert!(r.ribbon.iter().any(|i| i.plugin_id == "inspiration"));
        assert!(r.commands.iter().any(|c| c.plugin_id == "inspiration"));
        assert!(r.status.iter().any(|s| s.plugin_id == "inspiration"));
        assert!(r.commands.len() >= 8);
    }
}
