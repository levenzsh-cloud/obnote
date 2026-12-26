//! AppView: actions (split from main.rs, mechanical move).

use crate::*;

impl AppView {
    pub(crate) fn run_action(&mut self, action: CommandAction, cx: &mut Context<Self>) {
        match action {
            CommandAction::OpenLocalGraph => {
                self.open_local_graph();
            }
            CommandAction::NewCanvas => {
                self.new_canvas();
            }
            CommandAction::OpenGraph => {
                if let Some(leaf) = self.layout.leaf_mut(self.focused_leaf) {
                    leaf.graph = true;
                }
                self.graph_state.local = false;
                self.graph_state.invalidate();
                self.status_msg = "图谱视图".into();
                self.persist_workspace();
            }
            CommandAction::NewNote => {
                let folder = self
                    .settings
                    .new_note_folder
                    .trim()
                    .trim_matches('/')
                    .to_string();
                // 默认编辑器=块编辑器时新建笔记直接建 .xml 富文档。
                if self.settings.default_editor == DefaultEditor::Block {
                    self.new_qdoc_in(&folder);
                } else {
                    self.create_note_in(&folder);
                }
            }
            CommandAction::OpenInBlockEditor => self.open_active_in_block_editor(),
            CommandAction::OpenDailyNote => {
                if let Some(rel) = self
                    .index
                    .entries
                    .keys()
                    .find(|k| k.starts_with("日记/"))
                    .cloned()
                {
                    self.open_note(&rel);
                } else {
                    self.status_msg = "未找到日记笔记".into();
                }
            }
            CommandAction::ToggleLeftSidebar => {
                self.left_visible = !self.left_visible;
                self.persist_workspace();
            }
            CommandAction::ToggleRightSidebar => {
                self.right_visible = !self.right_visible;
                self.persist_workspace();
            }
            CommandAction::ToggleEditMode => self.toggle_edit(),
            CommandAction::OpenQuickSwitcher => {
                self.open_palette(PaletteMode::Notes);
            }
            CommandAction::SplitRight => self.split_focused(SplitDir::Vertical, None),
            CommandAction::SplitDown => self.split_focused(SplitDir::Horizontal, None),
            CommandAction::CloseSplit => self.close_focused_split(),
            CommandAction::OpenSettings => {
                self.settings_open = true;
                self.editing_field = None;
            }
            CommandAction::InsertTemplate => self.open_template_picker(),
            CommandAction::NewBase => self.new_base(),
            CommandAction::NewQBase => self.new_qbase_in(""),
            CommandAction::NewQDoc => self.new_qdoc_in(""),
            CommandAction::OpenAssets => {
                self.left_visible = true;
                self.left_view = LeftView::Assets;
                self.persist_workspace();
            }
            CommandAction::ImportCsv => self.open_csv_import(cx),
            CommandAction::OpenAi => self.open_ai_sidebar(None),
            CommandAction::OpenReviewCenter => self.open_review_center(),
            CommandAction::OpenMcpSettings => {
                self.settings_open = true;
                self.settings_page = SettingsPage::Mcp;
            }
            CommandAction::InsertInspiration => {
                if let Some(note) = self.active_note() {
                    let rel = note.rel_path.clone();
                    let link = match self.settings.link_format {
                        LinkFormat::Wikilink => "[[欢迎使用 obnote]]".to_string(),
                        LinkFormat::Markdown => {
                            "[欢迎使用 obnote](欢迎使用%20obnote.md)".to_string()
                        }
                    };
                    let addition = format!(
                        "\n> [!quote] 灵感卡片\n> 把想法先写下来，结构会自己浮现。见 {link}。\n"
                    );
                    let leaf = self.focused_leaf;
                    self.ensure_editor(leaf, &rel);
                    if let Some(ed) = self.editors.get_mut(&(leaf, rel.clone())) {
                        ed.text.push_str(&addition);
                        ed.dirty = true;
                    }
                    self.after_edit(cx);
                    self.status_msg = "灵感卡片已插入当前笔记".into();
                }
            }
            CommandAction::PluginCommand {
                plugin_id,
                command_id,
            } => {
                self.run_plugin_command(&plugin_id, &command_id, cx);
            }
            CommandAction::OpenPluginView { plugin_id, view_id } => {
                self.open_plugin_view(&plugin_id, &view_id);
            }
        }
        cx.notify();
    }

    /// 插入模板 command: open the template picker (palette in
    /// Templates mode), or explain why there is nothing to insert.
    pub(crate) fn open_template_picker(&mut self) {
        if !self.settings.core_templates_enabled {
            self.status_msg = "模板核心插件未启用（设置 → 核心插件）".into();
            return;
        }
        if self.active_rel().map(|r| is_empty_tab(&r)).unwrap_or(true) {
            self.status_msg = "先打开一篇笔记，再插入模板".into();
            return;
        }
        if templates::list_templates(&self.index.root, &self.settings.template_folder).is_empty() {
            self.status_msg = format!(
                "模板文件夹「{}」里还没有模板（设置 → 核心插件 → 模板）",
                self.settings.template_folder
            );
            return;
        }
        self.open_palette(PaletteMode::Templates);
    }

    /// Insert template `rel` at the caret as one undo step,
    /// replacing {{title}}/{{date}}/{{time}} variables.
    pub(crate) fn insert_template(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Ok(raw) = std::fs::read_to_string(self.index.root.join(rel)) else {
            self.status_msg = format!("读取模板失败：{rel}");
            return;
        };
        let Some(note_rel) = self.active_rel() else {
            self.status_msg = "先打开一篇笔记，再插入模板".into();
            return;
        };
        if self.mode_of(self.focused_leaf) == EditorMode::Reading {
            self.set_mode(self.focused_leaf, EditorMode::LivePreview);
        }
        let title = index::title_of(&note_rel);
        let rendered = templates::render(&raw, &title, &templates::now_parts());
        let leaf = self.focused_leaf;
        self.ensure_editor(leaf, &note_rel);
        if let Some(ed) = self.editors.get_mut(&(leaf, note_rel.clone())) {
            ed.insert_text(&rendered);
        }
        self.after_edit(cx);
        self.status_msg = format!("已插入模板 {}", index::title_of(rel));
    }

    /// Body for a newly created note: the configured default
    /// template rendered with the new title, or empty.
    pub(crate) fn new_note_content(&self, title: &str) -> String {
        if !self.settings.core_templates_enabled
            || !self.settings.template_on_new_note
            || self.settings.default_template.trim().is_empty()
        {
            return String::new();
        }
        let rel = self.settings.default_template.trim();
        match std::fs::read_to_string(self.index.root.join(rel)) {
            Ok(raw) => templates::render(&raw, title, &templates::now_parts()),
            Err(_) => String::new(),
        }
    }
}
