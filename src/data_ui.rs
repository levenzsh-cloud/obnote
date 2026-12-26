//! P2 data-layer UI: typed Properties panel, Bases table/board views,
//! attachments panel, CSV import dialog, embeds. Pure logic lives in
//! `properties` / `base` / `assets` / `csv_import`; this module is the
//! GPUI surface over them, in Obsidian's density and interaction shape.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    div, img, prelude::*, px, AnyElement, Context, CursorStyle, Div, MouseButton, MouseDownEvent,
    SharedString, Stateful,
};

use crate::assets::{format_size, reference_map, AssetKind};
use crate::base::{self, BaseDef, BaseView, NoteData, ViewKind};
use crate::csv_import::{self, ColumnRole, CsvTable};
use crate::icons::icon;
use crate::properties::{self, PropType, PropValue};
use crate::*;

/// Inline property value editor (Properties panel / new property row).
pub struct PropEdit {
    pub rel: String,
    pub key: String,
    pub buffer: String,
    /// Editing the key name of a brand-new property first.
    pub editing_key: bool,
}

#[derive(Clone)]
pub struct CellEdit {
    pub rel: String,
    pub column: String,
    pub buffer: String,
}

/// Relation 单元格编辑器（搜索选笔记、多选、toggle 即写回）。
#[derive(Clone)]
pub struct RelationEdit {
    pub note_rel: String,
    pub column: String,
    pub query: String,
    /// 已选目标 rel_path（保序）
    pub selected: Vec<String>,
    /// 键盘高亮候选下标
    pub index: usize,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

/// 日历改期/排期的撤销记录（写回前的逆写计划）。
#[derive(Clone)]
pub struct CalUndo {
    pub note_rel: String,
    pub label: String,
    pub writes: Vec<(String, Option<String>)>,
}

#[derive(Default)]
pub struct BaseUiState {
    pub view_idx: usize,
    /// Quick filter text (substring over title + cell displays).
    pub filter: String,
    pub filter_focused: bool,
    pub editing: Option<CellEdit>,
    /// (column, descending) header-click sort, overrides the .base sort.
    pub sort_override: Option<(String, bool)>,
    /// Board card being dragged (note rel) + hovered group name.
    pub drag_card: Option<String>,
    pub drag_over: Option<String>,
    pub drag_x: f32,
    pub drag_y: f32,
    /// Column width drag: (column, start_x, start_w).
    pub col_drag: Option<(String, f32, f32)>,
    pub relation_edit: Option<RelationEdit>,
    /// rollup 单元格缓存（索引 generation 变化时清空；
    /// 增量失效 API 见 base::CellCache::invalidate）
    pub cell_cache: std::cell::RefCell<base::CellCache>,
    pub cache_generation: std::cell::Cell<u64>,
    /// 日历视图：锚点日 / 显示模式 / 选中日（YYYY-MM-DD 文本）。
    pub cal_anchor: Option<String>,
    pub cal_mode: Option<String>,
    pub cal_selected: Option<String>,
    pub cal_undo: Option<CalUndo>,
    /// 无日期行点选排期：等待点选目标日的笔记 rel。
    pub cal_schedule_pick: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum CsvFocus {
    Path,
    Folder,
}

pub struct CsvUi {
    pub path: String,
    pub folder: String,
    pub focus: CsvFocus,
    pub table: Option<CsvTable>,
    pub roles: Vec<ColumnRole>,
    pub error: Option<String>,
    pub report: Option<String>,
}

impl CsvUi {
    pub fn new() -> CsvUi {
        CsvUi {
            path: String::new(),
            folder: String::new(),
            focus: CsvFocus::Path,
            table: None,
            roles: Vec::new(),
            error: None,
            report: None,
        }
    }
}

pub fn prop_type_icon(ty: PropType) -> &'static str {
    match ty {
        PropType::Text => "type",
        PropType::Number => "hash",
        PropType::Checkbox => "square-check",
        PropType::Date => "calendar",
        PropType::Datetime => "calendar-clock",
        PropType::Tags => "tags",
        PropType::Aliases => "link",
        PropType::List => "list",
        PropType::Link => "link",
    }
}

impl AppView {
    // ---------------------------------------------------------------
    // Shared helpers
    // ---------------------------------------------------------------

    pub fn note_data_all(&self) -> Vec<NoteData> {
        self.core
            .index
            .entries
            .values()
            .map(|n| NoteData {
                rel_path: n.rel_path.clone(),
                title: n.title.clone(),
                folder: n
                    .rel_path
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_string())
                    .unwrap_or_default(),
                tags: n.tags.clone(),
                props: n.props.clone(),
                links: n
                    .outlinks
                    .iter()
                    .map(|l| {
                        self.core
                            .index
                            .resolve_link(&l.target, Some(&n.rel_path))
                            .unwrap_or_else(|| l.target.clone())
                    })
                    .collect(),
                mtime: n
                    .mtime
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64),
                ctime: None,
                size: n.size,
            })
            .collect()
    }

    /// Current content of a note: dirty editor buffer wins, then index,
    /// then disk.
    pub fn note_content(&self, rel: &str) -> Option<String> {
        for ((_, r), ed) in &self.edit.editors {
            if r == rel && ed.dirty {
                return Some(ed.text.clone());
            }
        }
        self.core
            .index
            .note(rel)
            .and_then(|n| n.content.clone())
            .or_else(|| std::fs::read_to_string(self.core.index.root.join(rel)).ok())
    }

    /// Write new full content for a note through vaultfs + index,
    /// syncing any open editor buffers. Conflicts block the write.
    pub fn write_note_content(&mut self, rel: &str, content: &str) -> Result<(), String> {
        if rel.ends_with(".xml") {
            // 投影文本永不直接落盘（会覆盖块树）；属性/待办写回
            // 走 qdoc_index 翻译，正文在富文档编辑器里改。
            return Err("富文档不能以文本形式写回，请在富文档编辑器中修改".into());
        }
        if self.sync.conflicts.contains_key(rel) {
            return Err("该笔记有外部修改冲突，先在横幅中处理".into());
        }
        vaultfs::atomic_write(&self.core.index.root, rel, content.as_bytes())?;
        self.record_self_write(rel, content);
        self.core.index.upsert_content(rel, content);
        for ((_, r), ed) in self.edit.editors.iter_mut() {
            if r == rel {
                ed.text = content.to_string();
                ed.anchor = ed.anchor.min(content.len());
                ed.head = ed.head.min(content.len());
                while ed.anchor > 0 && !content.is_char_boundary(ed.anchor) {
                    ed.anchor -= 1;
                }
                while ed.head > 0 && !content.is_char_boundary(ed.head) {
                    ed.head -= 1;
                }
                ed.dirty = false;
            }
        }
        Ok(())
    }

    /// Set one typed property (Properties panel / table cell / board
    /// drag / plugin data.setProperty share this path).
    pub fn write_property(
        &mut self,
        rel: &str,
        key: &str,
        ty: PropType,
        input: &str,
    ) -> Result<(), String> {
        if rel.ends_with(".xml") {
            let value = qdoc_prop_value(ty, input)?;
            return self.write_qdoc_property(rel, key, Some(value));
        }
        let content = self
            .note_content(rel)
            .ok_or_else(|| format!("笔记不存在：{rel}"))?;
        let yaml = properties::format_value(ty, input)?;
        let updated = properties::set_property(&content, key, &yaml)?;
        self.write_note_content(rel, &updated)
    }

    /// `.xml` 属性写回：改 <properties> 后序列化整篇，未知块
    /// 原样保留；打开中的富文档状态同步（stamp 更新防重载）。
    pub fn write_qdoc_property(
        &mut self,
        rel: &str,
        key: &str,
        value: Option<crate::qdoc::props::Value>,
    ) -> Result<(), String> {
        self.qdoc_save(rel);
        let xml = std::fs::read_to_string(self.core.index.root.join(rel))
            .map_err(|e| format!("读取富文档失败：{e}"))?;
        let updated = crate::qdoc_index::set_property_xml(&xml, key, value)?;
        vaultfs::atomic_write(&self.core.index.root, rel, updated.as_bytes())?;
        self.record_self_write(rel, &updated);
        self.core.index.upsert_content(rel, &updated);
        self.qdoc_reload(rel);
        Ok(())
    }

    pub fn delete_property(&mut self, rel: &str, key: &str) -> Result<(), String> {
        if rel.ends_with(".xml") {
            return self.write_qdoc_property(rel, key, None);
        }
        let content = self
            .note_content(rel)
            .ok_or_else(|| format!("笔记不存在：{rel}"))?;
        let updated = properties::remove_property(&content, key)?;
        self.write_note_content(rel, &updated)
    }

    /// Effective type of a property: user override > inferred.
    pub fn effective_prop_type(&self, key: &str, inferred: PropType) -> PropType {
        self.data.prop_types.get(key).copied().unwrap_or(inferred)
    }

    pub fn load_prop_types(&mut self) {
        let path = self.core.index.root.join(".obnote/property-types.json");
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(map) = serde_json::from_str::<BTreeMap<String, String>>(&text) {
                self.data.prop_types = map
                    .into_iter()
                    .filter_map(|(k, v)| PropType::from_str(&v).map(|t| (k, t)))
                    .collect();
            }
        }
    }

    pub fn save_prop_types(&self) {
        let map: BTreeMap<&str, &str> = self
            .data
            .prop_types
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        if let Ok(text) = serde_json::to_string_pretty(&map) {
            let _ = vaultfs::atomic_write(
                &self.core.index.root,
                ".obnote/property-types.json",
                text.as_bytes(),
            );
        }
    }
}

/// Properties 面板/单元格的 (类型, 输入) -> qdoc props 值，
/// 与 .md 的 format_value 同语义（链接/列表拆分一致）。
fn qdoc_prop_value(ty: PropType, input: &str) -> Result<crate::qdoc::props::Value, String> {
    use crate::qdoc::props::Value;
    let yaml = properties::format_value(ty, input)?;
    // format_value 产出 YAML 标量/流列表文本；借 props 解析回值。
    let probe = format!("k: {yaml}\n");
    crate::qdoc::props::get(&probe, "k")
        .map(|p| p.value)
        .ok_or_else(|| format!("属性值不合法：{input}"))
        .map(|v| match (ty, v) {
            (PropType::Tags | PropType::Aliases | PropType::List, Value::Text(s))
                if !s.is_empty() =>
            {
                Value::List(vec![s])
            }
            (_, v) => v,
        })
}

impl AppView {
    // ---------------------------------------------------------------
    // Properties panel (reading + Live Preview header)
    // ---------------------------------------------------------------

    pub fn render_properties_panel(&self, rel: &str, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        if !self.core.settings.show_properties {
            return div();
        }
        let Some(content) = self.note_content(rel) else {
            return div();
        };
        let parsed = properties::parse_properties(&content);
        if !parsed.has_frontmatter && parsed.properties.is_empty() {
            // Obsidian shows an "添加属性" affordance on hover; keep a
            // quiet one-line entry so properties are discoverable.
            let rel_owned = rel.to_string();
            return div().mb(px(12.)).child(
                div()
                    .id(SharedString::from(format!("prop-add-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .hover(|s| s.text_color(c(t.text_muted)))
                    .child(icon("plus", 14., c(t.text_faint)))
                    .child("添加属性")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_active_input(ActiveInput::Prop);
                        this.data.prop_edit = Some(PropEdit {
                            rel: rel_owned.clone(),
                            key: String::new(),
                            buffer: String::new(),
                            editing_key: true,
                        });
                        cx.notify();
                    })),
            );
        }
        let collapsed = self.data.props_collapsed.contains(rel);
        let rel_owned = rel.to_string();
        let mut panel = div()
            .flex()
            .flex_col()
            .mb(px(16.))
            .pb(px(10.))
            .border_b_1()
            .border_color(c(t.border));
        panel = panel.child(
            div()
                .id(SharedString::from(format!("prop-head-{rel}")))
                .flex()
                .items_center()
                .gap(px(4.))
                .py(px(2.))
                .child(icon(
                    if collapsed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    14.,
                    c(t.text_faint),
                ))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text_faint))
                        .child("属性"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.data.props_collapsed.remove(&rel_owned) {
                        this.data.props_collapsed.insert(rel_owned.clone());
                    }
                    cx.notify();
                })),
        );
        if let Some(err) = &parsed.error {
            panel = panel.child(
                div()
                    .mt(px(4.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .bg(rgb(0xe8a13a).opacity(0.12))
                    .text_size(px(12.5))
                    .text_color(c(t.text_muted))
                    .child(format!("属性 YAML 无法解析，已只读显示：{err}")),
            );
        }
        if !collapsed {
            for prop in &parsed.properties {
                panel =
                    panel.child(self.render_property_row(rel, prop, parsed.error.is_some(), cx));
            }
            // New-property editing row / add affordance.
            if let Some(edit) = &self.data.prop_edit {
                if edit.rel == rel && edit.editing_key {
                    panel = panel.child(self.render_prop_edit_row(rel, cx));
                }
            }
            let rel_owned = rel.to_string();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("prop-add-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .mt(px(2.))
                    .py(px(3.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .hover(|s| s.text_color(c(t.text_muted)))
                    .child(icon("plus", 14., c(t.text_faint)))
                    .child("添加属性")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_active_input(ActiveInput::Prop);
                        this.data.prop_edit = Some(PropEdit {
                            rel: rel_owned.clone(),
                            key: String::new(),
                            buffer: String::new(),
                            editing_key: true,
                        });
                        cx.notify();
                    })),
            );
        }
        panel
    }

    fn render_prop_edit_row(&self, rel: &str, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let edit = self.data.prop_edit.as_ref().unwrap();
        let _ = cx;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(3.))
            .child(icon("type", 15., c(t.text_faint)))
            .child(
                div()
                    .w(px(140.))
                    .flex_none()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(c(t.bg_hover))
                    .border_1()
                    .border_color(c(t.accent))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text))
                    .child(format!("{}▏", edit.key)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_faint))
                    .child("输入属性名，回车后填值（Esc 取消）"),
            )
            .child(div().hidden().child(rel.to_string()))
    }

    fn render_property_row(
        &self,
        rel: &str,
        prop: &properties::Property,
        read_only_all: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let ty = self.effective_prop_type(&prop.key, prop.ty);
        let editable = prop.editable && !read_only_all;
        let editing = self
            .data
            .prop_edit
            .as_ref()
            .map(|e| e.rel == rel && e.key == prop.key && !e.editing_key)
            .unwrap_or(false);
        let rel_owned = rel.to_string();
        let key_owned = prop.key.clone();
        let group = format!("prop-row-{rel}-{}", prop.key);

        let value_el: AnyElement = if editing {
            let buffer = self.data.prop_edit.as_ref().unwrap().buffer.clone();
            div()
                .flex_1()
                .min_w(px(0.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(c(t.bg_hover))
                .border_1()
                .border_color(c(t.accent))
                .text_size(px(13.5))
                .text_color(c(t.text))
                .child(format!("{buffer}▏"))
                .into_any_element()
        } else {
            match &prop.value {
                PropValue::Bool(b) => {
                    let b = *b;
                    let rel2 = rel_owned.clone();
                    let key2 = key_owned.clone();
                    div()
                        .id(SharedString::from(format!("prop-check-{rel}-{}", prop.key)))
                        .size(px(17.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(b, |d| d.bg(c(t.accent_deep)))
                        .when(!b, |d| d.border_1().border_color(c(t.text_faint)))
                        .when(b, |d| d.child(icon("check", 12., c(0xffffff))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if editable {
                                match this.write_property(
                                    &rel2,
                                    &key2,
                                    PropType::Checkbox,
                                    if b { "false" } else { "true" },
                                ) {
                                    Ok(()) => {}
                                    Err(e) => this.core.status_msg = e,
                                }
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                PropValue::List(items)
                    if matches!(ty, PropType::Tags | PropType::Aliases | PropType::List) =>
                {
                    let mut row = div().flex().flex_wrap().gap(px(5.)).flex_1().min_w(px(0.));
                    for item in items {
                        row = row.child(
                            div()
                                .px(px(8.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(rgb(t.accent).opacity(0.14))
                                .text_size(px(12.5))
                                .text_color(c(t.accent))
                                .child(if ty == PropType::Tags {
                                    format!("#{item}")
                                } else {
                                    item.clone()
                                }),
                        );
                    }
                    if items.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(13.5))
                                .text_color(c(t.text_faint))
                                .child("空"),
                        );
                    }
                    row.into_any_element()
                }
                PropValue::Link(target) => {
                    let target = target.clone();
                    let rel2 = rel_owned.clone();
                    div()
                        .id(SharedString::from(format!("prop-link-{rel}-{}", prop.key)))
                        .text_size(px(13.5))
                        .text_color(c(t.accent))
                        .hover(|s| s.text_color(c(t.accent_deep)))
                        .child(target.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(dest) = this.core.index.resolve_link(&target, Some(&rel2)) {
                                this.open_note(&dest);
                            } else {
                                this.core.status_msg = format!("未找到链接目标：{target}");
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                PropValue::Null => div()
                    .text_size(px(13.5))
                    .text_color(c(t.text_faint))
                    .child("空")
                    .into_any_element(),
                other => div()
                    .text_size(px(13.5))
                    .text_color(c(t.text))
                    .child(other.display())
                    .into_any_element(),
            }
        };

        let rel_click = rel_owned.clone();
        let key_click = key_owned.clone();
        let initial = match &prop.value {
            PropValue::List(items) => items.join(", "),
            PropValue::Link(target) => target.clone(),
            other => other.display(),
        };
        let rel_del = rel_owned.clone();
        let key_del = key_owned.clone();
        let rel_type = rel_owned.clone();
        let key_type = key_owned.clone();

        div()
            .id(SharedString::from(group.clone()))
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(3.))
            .rounded(px(4.))
            .hover(|s| s.bg(c(t.bg_hover)))
            .child(
                div()
                    .id(SharedString::from(format!("prop-type-{rel}-{}", prop.key)))
                    .flex_none()
                    .child(icon(prop_type_icon(ty), 15., c(t.text_faint)))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        let pos = event.position();
                        this.prop_type_menu(
                            rel_type.clone(),
                            key_type.clone(),
                            f32::from(pos.x),
                            f32::from(pos.y),
                        );
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .w(px(140.))
                    .flex_none()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(prop.key.clone()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("prop-val-{rel}-{}", prop.key)))
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .when(editable && !matches!(prop.value, PropValue::Bool(_)), |d| {
                        d
                    })
                    .child(value_el)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if editable && !matches!(this.data.prop_edit.as_ref().map(|e| e.key.as_str()), Some(k) if k == key_click) {
                            this.set_active_input(ActiveInput::Prop);
                            this.data.prop_edit = Some(PropEdit {
                                rel: rel_click.clone(),
                                key: key_click.clone(),
                                buffer: initial.clone(),
                                editing_key: false,
                            });
                        }
                        cx.notify();
                    })),
            )
            .when(!editable, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(c(t.text_faint))
                        .child("只读"),
                )
            })
            .when(editable, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("prop-del-{rel}-{}", prop.key)))
                        .flex_none()
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .child(icon("x", 14., c(t.text_faint)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.delete_property(&rel_del, &key_del) {
                                Ok(()) => {
                                    this.core.status_msg = format!("已删除属性 {key_del}");
                                }
                                Err(e) => this.core.status_msg = e,
                            }
                            cx.notify();
                        })),
                )
            })
    }

    /// Type-picker menu for a property (click its type icon).
    pub fn prop_type_menu(&mut self, rel: String, key: String, x: f32, y: f32) {
        let mut items = Vec::new();
        let mut actions = std::collections::HashMap::new();
        for ty in PropType::all() {
            let id = format!("type-{}", ty.as_str());
            items.push(menu::MenuItem::new(&id, ty.label_cn()).icon(ty.icon_name()));
            actions.insert(
                id,
                MenuAction::PropSetType {
                    key: key.clone(),
                    ty: *ty,
                },
            );
        }
        items.push(
            menu::MenuItem::new("del", "删除属性")
                .icon("trash")
                .danger()
                .sep(),
        );
        actions.insert("del".into(), MenuAction::PropDelete { rel, key });
        self.overlays.context_menu = Some(OpenMenu {
            x,
            y,
            items,
            actions,
            selected: None,
            submenu: None,
            sub_selected: None,
        });
    }
}

pub fn compare_prop(a: &PropValue, b: &PropValue) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (PropValue::Null, PropValue::Null) => Ordering::Equal,
        (PropValue::Null, _) => Ordering::Greater,
        (_, PropValue::Null) => Ordering::Less,
        (PropValue::Number(x), PropValue::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (PropValue::Bool(x), PropValue::Bool(y)) => x.cmp(y),
        _ => a.display().cmp(&b.display()),
    }
}

impl AppView {
    // ---------------------------------------------------------------
    // Bases database views
    // ---------------------------------------------------------------

    pub fn load_base_def(&self, rel: &str) -> Result<BaseDef, String> {
        let text = std::fs::read_to_string(self.core.index.root.join(rel))
            .map_err(|e| format!("读取 {rel} 失败：{e}"))?;
        base::parse_base(&text)
    }

    fn base_rows(
        &self,
        def: &BaseDef,
        view: &BaseView,
        state: &BaseUiState,
        notes: &[NoteData],
    ) -> Vec<usize> {
        let mut rows = base::query(def, view, notes);
        if let Some((col, desc)) = &state.sort_override {
            let col = col.clone();
            let desc = *desc;
            rows.sort_by(|&a, &b| {
                let ord = compare_prop(
                    &base::cell_value_in(def, &notes[a], &col, Some(notes)),
                    &base::cell_value(def, &notes[b], &col),
                );
                if desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
        }
        if !state.filter.trim().is_empty() {
            let q = state.filter.trim().to_lowercase();
            rows.retain(|&i| {
                let note = &notes[i];
                note.title.to_lowercase().contains(&q)
                    || view.columns.iter().any(|col| {
                        base::cell_value_in(def, note, col, Some(notes))
                            .display()
                            .to_lowercase()
                            .contains(&q)
                    })
            });
        }
        rows
    }

    pub fn render_base_view(&mut self, rel: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let def = match self.load_base_def(rel) {
            Ok(def) => def,
            Err(err) => {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(32.))
                    .text_size(px(13.5))
                    .text_color(c(t.text_muted))
                    .child(format!("数据库定义有误：{err}"))
                    .into_any_element();
            }
        };
        let view_idx = {
            let state = self.data.base_states.entry(rel.to_string()).or_default();
            if state.view_idx >= def.views.len() {
                state.view_idx = 0;
            }
            state.view_idx
        };
        let view = def.views[view_idx].clone();
        let notes = self.note_data_all();
        let rows = {
            let state = self.data.base_states.get(rel).unwrap();
            self.base_rows(&def, &view, state, &notes)
        };
        let state = self.data.base_states.get(rel).unwrap();
        let rel_owned = rel.to_string();

        // Toolbar: view switcher + filter + count + new note.
        let mut toolbar = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .py(px(8.))
            .flex_none()
            .border_b_1()
            .border_color(c(t.border));
        for (i, v) in def.views.iter().enumerate() {
            let active = i == state.view_idx;
            let rel2 = rel_owned.clone();
            toolbar = toolbar.child(
                div()
                    .id(SharedString::from(format!("base-view-{rel}-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .when(active, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(icon(
                        match v.kind {
                            ViewKind::Table => "table",
                            ViewKind::Board => "square-kanban",
                            ViewKind::Cards => "layout-grid",
                            ViewKind::Calendar => "calendar",
                        },
                        14.,
                        c(if active { t.text } else { t.text_muted }),
                    ))
                    .child(
                        div()
                            .text_size(px(self.ui_fs()))
                            .text_color(c(if active { t.text } else { t.text_muted }))
                            .child(v.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.data.base_states.get_mut(&rel2) {
                            s.view_idx = i;
                            s.editing = None;
                        }
                        cx.notify();
                    })),
            );
        }
        let filter_text = state.filter.clone();
        let filter_focused = state.filter_focused;
        let rel_filter = rel_owned.clone();
        toolbar = toolbar
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("base-filter-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .w(px(200.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(if filter_focused { t.accent } else { t.border }))
                    .child(icon("filter", 13., c(t.text_faint)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(if filter_text.is_empty() {
                                t.text_faint
                            } else {
                                t.text
                            }))
                            .child(if filter_text.is_empty() {
                                "筛选…".to_string()
                            } else if filter_focused {
                                format!("{filter_text}▏")
                            } else {
                                filter_text.clone()
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_active_input(ActiveInput::BaseCell);
                        if let Some(s) = this.data.base_states.get_mut(&rel_filter) {
                            s.filter_focused = true;
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child(format!("{} 条", rows.len())),
            )
            .child(
                div()
                    .id(SharedString::from(format!("base-new-{rel}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(c(t.accent_deep))
                    .hover(|s| s.opacity(0.88))
                    .child(icon("plus", 13., c(0xffffff)))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(0xffffff))
                            .child("新建"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_action(CommandAction::NewNote, cx);
                        cx.notify();
                    })),
            );

        let body = match view.kind {
            ViewKind::Table => self.render_base_table(rel, &def, &view, &notes, &rows, false, cx),
            ViewKind::Board => self.render_base_board(rel, &def, &view, &notes, &rows, cx),
            ViewKind::Cards => self.render_base_cards(rel, &def, &view, &notes, &rows, cx),
            ViewKind::Calendar => {
                self.render_base_calendar(rel, view_idx, &def, &view, &notes, &rows, false, cx)
            }
        };
        let rel_move = rel_owned.clone();
        let rel_up = rel_owned.clone();
        div()
            .id(SharedString::from(format!("base-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .relative()
            .child(toolbar)
            .child(body)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let x = f32::from(event.position.x);
                let y = f32::from(event.position.y);
                let mut changed = false;
                if let Some(s) = this.data.base_states.get_mut(&rel_move) {
                    if s.drag_card.is_some() {
                        s.drag_x = x;
                        s.drag_y = y;
                        changed = true;
                    }
                    if let Some((col, start_x, start_w)) = s.col_drag.clone() {
                        let w = (start_w + x - start_x).clamp(60., 480.);
                        this.data
                            .base_col_widths
                            .entry(rel_move.clone())
                            .or_default()
                            .insert(col, w as f64);
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    this.finish_base_drag(&rel_up);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// Mouse-up after board card drag / column resize: commit.
    pub fn finish_base_drag(&mut self, rel: &str) {
        let (col_dragging, drag) = match self.data.base_states.get_mut(rel) {
            Some(state) => (
                state.col_drag.take().is_some(),
                state
                    .drag_card
                    .take()
                    .map(|card| (card, state.drag_over.take(), state.view_idx)),
            ),
            None => return,
        };
        if col_dragging {
            // Persist widths into the .base file (columnWidths).
            if let Ok(mut def) = self.load_base_def(rel) {
                if let Some(widths) = self.data.base_col_widths.get(rel) {
                    for view in def.views.iter_mut() {
                        for (col, w) in widths {
                            view.column_widths.insert(col.clone(), *w);
                        }
                    }
                    let yaml = base::to_yaml(&def);
                    if vaultfs::atomic_write(&self.core.index.root, rel, yaml.as_bytes()).is_ok() {
                        self.core.index.upsert_other_file(rel);
                    }
                }
            }
            return;
        }
        let Some((card_rel, over, view_idx)) = drag else {
            return;
        };
        let Some(group) = over else { return };
        if group == "（无）" {
            return;
        }
        let Ok(def) = self.load_base_def(rel) else {
            return;
        };
        let view = &def.views[view_idx.min(def.views.len().saturating_sub(1))];
        let Some(group_by) = view.group_by.clone() else {
            return;
        };
        let current = self
            .core
            .index
            .note(&card_rel)
            .and_then(|n| n.props.get(&group_by).cloned());
        let current_group = match &current {
            Some(PropValue::List(items)) => {
                items.first().cloned().unwrap_or_else(|| "（无）".into())
            }
            Some(v) => {
                let d = v.display();
                if d.is_empty() {
                    "（无）".into()
                } else {
                    d
                }
            }
            None => "（无）".into(),
        };
        if group == current_group {
            return;
        }
        let ty = match &current {
            Some(PropValue::List(_)) => {
                if group_by == "tags" {
                    PropType::Tags
                } else {
                    PropType::List
                }
            }
            _ => PropType::Text,
        };
        match self.write_property(&card_rel, &group_by, ty, &group) {
            Ok(()) => {
                self.core.status_msg =
                    format!("已将 {} 移到「{group}」", index::title_of(&card_rel));
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    fn col_width(&self, rel: &str, view: &BaseView, column: &str) -> f32 {
        if let Some(w) = self
            .data
            .base_col_widths
            .get(rel)
            .and_then(|m| m.get(column))
        {
            return *w as f32;
        }
        if let Some(w) = view.column_widths.get(column) {
            return *w as f32;
        }
        match column {
            "file.name" => 220.,
            c if c.starts_with("formula.") => 110.,
            "done" => 70.,
            _ => 140.,
        }
    }

    pub fn render_base_table(
        &self,
        rel: &str,
        def: &BaseDef,
        view: &BaseView,
        notes: &[NoteData],
        rows: &[usize],
        embedded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let state = self.data.base_states.get(rel);
        let total_w: f32 = view
            .columns
            .iter()
            .map(|col| self.col_width(rel, view, col))
            .sum();
        // Header
        let mut header = div()
            .flex()
            .flex_none()
            .bg(c(t.bg_secondary))
            .border_b_1()
            .border_color(c(t.border));
        for col in &view.columns {
            let w = self.col_width(rel, view, col);
            let sorted = state.and_then(|s| s.sort_override.clone());
            let (is_sorted, desc) = match &sorted {
                Some((c0, d)) if c0 == col => (true, *d),
                _ => (false, false),
            };
            let rel_h = rel.to_string();
            let col_h = col.clone();
            let rel_drag = rel.to_string();
            let col_drag = col.clone();
            header = header.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(7.))
                    .border_r_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .id(SharedString::from(format!("base-h-{rel}-{col}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon(
                                if col.starts_with("formula.") {
                                    "sigma"
                                } else if col == "file.name" {
                                    "file"
                                } else {
                                    "type"
                                },
                                13.,
                                c(t.text_faint),
                            ))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(t.text_muted))
                                    .child(base::display_name(def, col).to_string()),
                            )
                            .when(is_sorted, |d| {
                                d.child(icon(
                                    if desc { "arrow-down" } else { "arrow-up" },
                                    12.,
                                    c(t.accent),
                                ))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.data.base_states.get_mut(&rel_h) {
                                    s.sort_override = match &s.sort_override {
                                        Some((c0, false)) if *c0 == col_h => {
                                            Some((col_h.clone(), true))
                                        }
                                        Some((c0, true)) if *c0 == col_h => None,
                                        _ => Some((col_h.clone(), false)),
                                    };
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("base-cw-{rel}-{col}")))
                            .absolute()
                            .right(px(-3.))
                            .top(px(0.))
                            .w(px(6.))
                            .h_full()
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    let start_w = this.col_width(
                                        &rel_drag,
                                        &this
                                            .load_base_def(&rel_drag)
                                            .map(|d| {
                                                d.views.into_iter().next().unwrap_or(BaseView {
                                                    kind: ViewKind::Table,
                                                    name: String::new(),
                                                    columns: Vec::new(),
                                                    sort: Vec::new(),
                                                    group_by: None,
                                                    ..BaseView::default()
                                                })
                                            })
                                            .unwrap_or(BaseView {
                                                kind: ViewKind::Table,
                                                name: String::new(),
                                                columns: Vec::new(),
                                                sort: Vec::new(),
                                                group_by: None,
                                                ..BaseView::default()
                                            }),
                                        &col_drag,
                                    );
                                    if let Some(s) = this.data.base_states.get_mut(&rel_drag) {
                                        s.col_drag = Some((
                                            col_drag.clone(),
                                            f32::from(event.position.x),
                                            start_w,
                                        ));
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }
        let mut table = div()
            .flex()
            .flex_col()
            .w(px(total_w.max(320.)))
            .child(header);
        let limit = if embedded { 8 } else { usize::MAX };
        for &i in rows.iter().take(limit) {
            let note = &notes[i];
            let mut row = div()
                .flex()
                .border_b_1()
                .border_color(c(t.border))
                .hover(|s| s.bg(c(t.bg_hover)));
            for col in &view.columns {
                row = row.child(self.render_base_cell(rel, def, view, note, notes, col, cx));
            }
            table = table.child(row);
        }
        if rows.is_empty() {
            table = table.child(
                div()
                    .px(px(14.))
                    .py(px(18.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("没有符合条件的笔记"),
            );
        }
        // 列页脚统计（summaries 声明；基于全部 rows 非截断后）
        if !view.summaries.is_empty() && !embedded {
            let mut footer = div()
                .flex()
                .bg(c(t.bg_secondary))
                .border_t_1()
                .border_color(c(t.border));
            for col in &view.columns {
                let w = self.col_width(rel, view, col);
                let text = match view.summaries.get(col) {
                    Some(agg) => {
                        let v = base::column_summary(def, notes, rows, col, agg);
                        let label = match agg.as_str() {
                            "sum" => "合计",
                            "avg" => "平均",
                            "count" => "计数",
                            "min" => "最小",
                            "max" => "最大",
                            "checked" => "完成率",
                            other => other,
                        };
                        if matches!(v, PropValue::Null) {
                            format!("{label} —")
                        } else if agg == "checked" || agg == "avg" {
                            format!("{label} {:.0}", v.display().parse::<f64>().unwrap_or(0.0))
                        } else {
                            format!("{label} {}", v.display())
                        }
                    }
                    None => String::new(),
                };
                footer = footer.child(
                    div()
                        .w(px(w))
                        .flex_none()
                        .px(px(10.))
                        .py(px(6.))
                        .border_r_1()
                        .border_color(c(t.border))
                        .text_size(px(12.))
                        .text_color(c(t.text_muted))
                        .child(text),
                );
            }
            table = table.child(footer);
        }
        div()
            .id(SharedString::from(format!("base-table-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_x_scroll()
            .overflow_y_scroll()
            .child(table)
            .into_any_element()
    }

    fn render_base_cell(
        &self,
        rel: &str,
        def: &BaseDef,
        view: &BaseView,
        note: &NoteData,
        notes: &[NoteData],
        column: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let w = self.col_width(rel, view, column);
        // formula 列走单元格缓存（rollup 重算贵）；索引变化即清空
        let value = if column.starts_with("formula.") {
            match self.data.base_states.get(rel) {
                Some(state) => {
                    if state.cache_generation.get() != self.core.index.generation {
                        state.cell_cache.borrow_mut().clear();
                        state.cache_generation.set(self.core.index.generation);
                    }
                    state.cell_cache.borrow_mut().get(def, note, column, notes)
                }
                None => base::cell_value_in(def, note, column, Some(notes)),
            }
        } else {
            base::cell_value_in(def, note, column, Some(notes))
        };
        let is_relation = def.relations.contains_key(column);
        let state = self.data.base_states.get(rel);
        let editing = state
            .and_then(|s| s.editing.clone())
            .filter(|e| e.rel == note.rel_path && e.column == column);
        let editable = !column.starts_with("file.") && !column.starts_with("formula.");
        let note_rel = note.rel_path.clone();
        let column_owned = column.to_string();
        let base_rel = rel.to_string();
        let initial = match &value {
            PropValue::List(items) => items.join(", "),
            PropValue::Link(target) => target.clone(),
            other => other.display(),
        };

        let inner: AnyElement = if let Some(edit) = editing {
            div()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(c(t.bg_hover))
                .border_1()
                .border_color(c(t.accent))
                .text_size(px(self.ui_fs()))
                .text_color(c(t.text))
                .child(format!("{}▏", edit.buffer))
                .into_any_element()
        } else if is_relation {
            // Relation chip：已解析目标可点击跳转，未解析灰显
            let targets = base::relation_target_paths(note, column, notes);
            let raw = note
                .props
                .get(column)
                .map(base::link_targets)
                .unwrap_or_default();
            let mut row = div().flex().flex_wrap().gap(px(4.)).items_center();
            if raw.is_empty() {
                row = row.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_faint))
                        .child("+ 选择"),
                );
            }
            for target_rel in &targets {
                let title = notes
                    .iter()
                    .find(|n| &n.rel_path == target_rel)
                    .map(|n| n.title.clone())
                    .unwrap_or_else(|| target_rel.clone());
                let open_rel = target_rel.clone();
                row = row.child(
                    div()
                        .id(SharedString::from(format!(
                            "rel-chip-{rel}-{}-{column}-{target_rel}",
                            note.rel_path
                        )))
                        .px(px(7.))
                        .py(px(0.))
                        .rounded_full()
                        .bg(rgb(t.accent).opacity(0.14))
                        .text_size(px(12.))
                        .text_color(c(t.accent))
                        .hover(|s| s.opacity(0.75))
                        .child(title)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            let mods = event.modifiers();
                            let new_tab = mods.control || mods.platform;
                            this.open_note_click(&open_rel, new_tab);
                            cx.notify();
                        })),
                );
            }
            if targets.len() < raw.len() {
                row = row.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c(t.text_faint))
                        .child(format!("{} 个未解析", raw.len() - targets.len())),
                );
            }
            row.into_any_element()
        } else if column == "file.name" {
            div()
                .text_size(px(13.5))
                .text_color(c(t.text))
                .child(note.title.clone())
                .into_any_element()
        } else {
            match &value {
                PropValue::Bool(b) => {
                    let b = *b;
                    div()
                        .size(px(16.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(b, |d| d.bg(c(t.accent_deep)))
                        .when(!b, |d| d.border_1().border_color(c(t.text_faint)))
                        .when(b, |d| d.child(icon("check", 11., c(0xffffff))))
                        .into_any_element()
                }
                PropValue::List(items) => {
                    let mut row = div().flex().flex_wrap().gap(px(4.));
                    for item in items {
                        row = row.child(
                            div()
                                .px(px(7.))
                                .py(px(0.))
                                .rounded_full()
                                .bg(rgb(t.accent).opacity(0.14))
                                .text_size(px(12.))
                                .text_color(c(t.accent))
                                .child(item.clone()),
                        );
                    }
                    row.into_any_element()
                }
                PropValue::Null => div()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("—")
                    .into_any_element(),
                PropValue::Number(n) => div()
                    .text_size(px(13.5))
                    .text_color(c(t.text))
                    .child(if n.fract() == 0. {
                        format!("{}", *n as i64)
                    } else {
                        let text = format!("{n:.2}");
                        text.trim_end_matches('0').trim_end_matches('.').to_string()
                    })
                    .into_any_element(),
                other => div()
                    .text_size(px(13.5))
                    .text_color(c(t.text))
                    .child(other.display())
                    .into_any_element(),
            }
        };

        div()
            .id(SharedString::from(format!(
                "base-cell-{rel}-{}-{column}",
                note.rel_path
            )))
            .w(px(w))
            .flex_none()
            .flex()
            .items_center()
            .px(px(10.))
            .py(px(6.))
            .border_r_1()
            .border_color(c(t.border))
            .child(inner)
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if is_relation {
                    this.set_active_input(ActiveInput::BaseCell);
                    let selected = {
                        let notes = this.note_data_all();
                        notes
                            .iter()
                            .find(|n| n.rel_path == note_rel)
                            .map(|n| base::relation_target_paths(n, &column_owned, &notes))
                            .unwrap_or_default()
                    };
                    if let Some(s) = this.data.base_states.get_mut(&base_rel) {
                        s.editing = None;
                        s.filter_focused = false;
                        s.relation_edit = Some(RelationEdit {
                            note_rel: note_rel.clone(),
                            column: column_owned.clone(),
                            query: String::new(),
                            selected,
                            index: 0,
                            anchor_x: f32::from(event.position().x),
                            anchor_y: f32::from(event.position().y),
                        });
                    }
                } else if column_owned == "file.name" {
                    this.open_note(&note_rel);
                } else if editable {
                    if matches!(
                        this.core
                            .index
                            .note(&note_rel)
                            .and_then(|n| n.props.get(&column_owned)),
                        Some(PropValue::Bool(_))
                    ) {
                        let cur = matches!(
                            this.core
                                .index
                                .note(&note_rel)
                                .and_then(|n| n.props.get(&column_owned)),
                            Some(PropValue::Bool(true))
                        );
                        if let Err(e) = this.write_property(
                            &note_rel,
                            &column_owned,
                            PropType::Checkbox,
                            if cur { "false" } else { "true" },
                        ) {
                            this.core.status_msg = e;
                        }
                    } else {
                        this.set_active_input(ActiveInput::BaseCell);
                        if let Some(s) = this.data.base_states.get_mut(&base_rel) {
                            s.editing = Some(CellEdit {
                                rel: note_rel.clone(),
                                column: column_owned.clone(),
                                buffer: initial.clone(),
                            });
                            s.filter_focused = false;
                        }
                    }
                }
                cx.notify();
            }))
    }

    pub fn render_base_board(
        &self,
        rel: &str,
        def: &BaseDef,
        view: &BaseView,
        notes: &[NoteData],
        rows: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let groups = base::group_notes(def, view, notes, rows);
        let state = self.data.base_states.get(rel);
        let drag_over = state.and_then(|s| s.drag_over.clone());
        let mut board = div()
            .id(SharedString::from(format!("base-board-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_x_scroll()
            .overflow_y_scroll()
            .flex()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .bg(c(t.bg_primary_alt));
        for (group, idxs) in &groups {
            let is_over = drag_over.as_deref() == Some(group.as_str());
            let rel_col = rel.to_string();
            let group_col = group.clone();
            let mut column = div()
                .id(SharedString::from(format!("base-col-{rel}-{group}")))
                .w(px(264.))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(if is_over { t.accent } else { t.border }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(2.))
                        .child(
                            div()
                                .text_size(px(self.ui_fs()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(group.clone()),
                        )
                        .child(
                            div()
                                .px(px(6.))
                                .rounded_full()
                                .bg(c(t.bg_active))
                                .text_size(px(11.))
                                .text_color(c(t.text_muted))
                                .child(format!("{}", idxs.len())),
                        ),
                )
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    if let Some(s) = this.data.base_states.get_mut(&rel_col) {
                        if s.drag_card.is_some() && s.drag_over.as_deref() != Some(&group_col) {
                            s.drag_over = Some(group_col.clone());
                            cx.notify();
                        }
                    }
                }));
            for &i in idxs {
                let note = &notes[i];
                column = column.child(self.render_board_card(rel, def, view, note, notes, cx));
            }
            board = board.child(column);
        }
        if groups.is_empty() {
            board = board.child(
                div()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("没有符合条件的笔记"),
            );
        }
        board.into_any_element()
    }

    /// .base card cover: a `cover`/`image`/`封面` property, else the
    /// first property whose value names an image file in the vault
    /// (plain path, `[[embed]]`, or `![[embed]]`). Aligns .base cards
    /// with the qbase gallery cover.
    fn base_card_cover(&self, note: &NoteData) -> Option<std::path::PathBuf> {
        let candidates = ["cover", "image", "封面", "图片"]
            .iter()
            .filter_map(|k| note.props.get(*k))
            .chain(note.props.values());
        for v in candidates {
            let raw = v.display();
            let raw = raw.trim().trim_start_matches('!').trim();
            let raw = raw
                .strip_prefix("[[")
                .and_then(|r| r.strip_suffix("]]"))
                .unwrap_or(raw)
                .split('|')
                .next()
                .unwrap_or(raw)
                .trim();
            if !crate::qbase::table::query::is_image_name(raw) {
                continue;
            }
            if let Some(path) = crate::qbase_gallery_ui::gallery_cover_path(
                &self.core.index.root,
                &note.rel_path,
                raw,
            ) {
                return Some(path);
            }
        }
        None
    }

    fn render_board_card(
        &self,
        rel: &str,
        def: &BaseDef,
        view: &BaseView,
        note: &NoteData,
        notes: &[NoteData],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme();
        let dragging = self
            .data
            .base_states
            .get(rel)
            .and_then(|s| s.drag_card.clone())
            .as_deref()
            == Some(note.rel_path.as_str());
        let mut card = div()
            .id(SharedString::from(format!(
                "base-card-{rel}-{}",
                note.rel_path
            )))
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(11.))
            .rounded(px(8.))
            .bg(c(t.bg_primary))
            .border_1()
            .border_color(c(t.border))
            .when(dragging, |d| d.opacity(0.45))
            .hover(|s| s.border_color(c(t.accent)));
        if let Some(path) = self.base_card_cover(note) {
            card = card.child(
                div()
                    .flex_none()
                    .h(px(120.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .child(
                        img(path)
                            .w_full()
                            .h(px(120.))
                            .object_fit(gpui::ObjectFit::Cover),
                    ),
            );
        }
        card = card.child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(t.text))
                .child(note.title.clone()),
        );
        for col in view.columns.iter().filter(|c| *c != "file.name") {
            let value = base::cell_value_in(def, note, col, Some(notes));
            if matches!(value, PropValue::Null) {
                continue;
            }
            if def.relations.contains_key(col.as_str()) {
                let targets = base::relation_target_paths(note, col, notes);
                if targets.is_empty() {
                    continue;
                }
                let mut chips = div().flex().flex_wrap().gap(px(4.));
                for target_rel in &targets {
                    let title = notes
                        .iter()
                        .find(|n| &n.rel_path == target_rel)
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| target_rel.clone());
                    let open_rel = target_rel.clone();
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!(
                                "rel-card-chip-{rel}-{}-{col}-{target_rel}",
                                note.rel_path
                            )))
                            .px(px(7.))
                            .rounded_full()
                            .bg(rgb(t.accent).opacity(0.14))
                            .text_size(px(12.))
                            .text_color(c(t.accent))
                            .hover(|s| s.opacity(0.75))
                            .child(title)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_note_click(&open_rel, {
                                    let m = event.modifiers();
                                    m.control || m.platform
                                });
                                cx.notify();
                            })),
                    );
                }
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c(t.text_faint))
                                .child(base::display_name(def, col).to_string()),
                        )
                        .child(chips),
                );
                continue;
            }
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(t.text_faint))
                            .child(base::display_name(def, col).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(t.text_muted))
                            .child(value.display()),
                    ),
            );
        }
        let rel_down = rel.to_string();
        let note_down = note.rel_path.clone();
        let note_click = note.rel_path.clone();
        card.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if let Some(s) = this.data.base_states.get_mut(&rel_down) {
                    s.drag_card = Some(note_down.clone());
                    s.drag_over = None;
                    s.drag_x = f32::from(event.position.x);
                    s.drag_y = f32::from(event.position.y);
                }
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            // A plain click (no drag to another group) opens the note;
            // finish_base_drag already ran on mouse-up and cleared
            // drag state, so check whether a move happened via status
            // is unreliable — instead open only when not just dragged:
            // mouse-up handler sets drag_card None after committing;
            // clicks after a group change still open, which matches
            // Obsidian loosely enough. Keep simple: open.
            this.open_note(&note_click);
            cx.notify();
        }))
    }

    /// 卡片视图：网格卡片（复用看板卡片渲染，无分组/拖拽分组）。
    pub fn render_base_cards(
        &self,
        rel: &str,
        def: &BaseDef,
        view: &BaseView,
        notes: &[NoteData],
        rows: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let mut grid = div()
            .id(SharedString::from(format!("base-cards-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .bg(c(t.bg_primary_alt));
        for &i in rows {
            grid = grid.child(
                div()
                    .w(px(264.))
                    .flex_none()
                    .child(self.render_board_card(rel, def, view, &notes[i], notes, cx)),
            );
        }
        if rows.is_empty() {
            grid = grid.child(
                div()
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("没有符合条件的笔记"),
            );
        }
        grid.into_any_element()
    }

    fn base_calendar_handler(
        &self,
        rel: &str,
        view_idx: usize,
        cx: &mut Context<Self>,
    ) -> crate::schema_ui::EventHandler {
        let weak = cx.weak_entity();
        let rel = rel.to_string();
        std::rc::Rc::new(move |event, payload, _window, cx| {
            let rel = rel.clone();
            let _ = weak.update(cx, |this, cx| {
                this.base_calendar_event(&rel, view_idx, &event, &payload);
                cx.notify();
            });
        })
    }

    /// 日历视图：复用宿主 Calendar 组件（月/周/日、多日条、
    /// 拖拽改期），条目来自筛选行集；无日期行进侧栏可拖入排期。
    pub fn render_base_calendar(
        &mut self,
        rel: &str,
        view_idx: usize,
        def: &BaseDef,
        view: &BaseView,
        notes: &[NoteData],
        rows: &[usize],
        embedded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme();
        let Some(fields) = base::calendar_fields(def, view, notes, rows) else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(px(32.))
                .text_size(px(13.5))
                .text_color(c(t.text_muted))
                .child(
                    "日历视图未找到日期字段：在 .base 视图里配置 dateField（属性名或 formula.<名>），\
                     或给笔记加 due/date 属性",
                )
                .into_any_element();
        };
        let (entries, undated) = base::calendar_entries(def, &fields, notes, rows);
        let state = self.data.base_states.get(rel);
        let today = {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            crate::schema_calendar::format_day(secs.div_euclid(86400))
        };
        let anchor = state
            .and_then(|s| s.cal_anchor.clone())
            .unwrap_or_else(|| today.clone());
        let mode = state
            .and_then(|s| s.cal_mode.clone())
            .or_else(|| view.calendar_mode.clone())
            .unwrap_or_else(|| "month".to_string());
        let selected = state.and_then(|s| s.cal_selected.clone());
        let undo = state.and_then(|s| s.cal_undo.clone());
        let pick = state.and_then(|s| s.cal_schedule_pick.clone());
        let owner = format!("base:{rel}");
        let handler = self.base_calendar_handler(rel, view_idx, cx);
        let node = serde_json::json!({
            "type": "calendar",
            "view": mode,
            "anchor": anchor,
            "today": today,
            "selected": selected,
            "weekStart": 1,
            "entries": entries.iter().map(|e| {
                let mut item = serde_json::json!({
                    "id": notes[e.note_idx].rel_path,
                    "title": e.title,
                    "start": e.start,
                    "draggable": e.draggable,
                });
                if let Some(end) = &e.end {
                    item["end"] = serde_json::json!(end);
                }
                if let Some(color) = &e.color {
                    item["color"] = serde_json::json!(color);
                }
                item
            }).collect::<Vec<_>>(),
            "eventOpen": "open",
            "eventNavigate": "navigate",
            "eventView": "view",
            "eventSelect": "select",
            "eventDouble": "double",
            "eventDrop": "drop",
        });
        let schema_theme = self.schema_theme();
        let calendar = crate::schema_calendar::render_calendar(
            &node,
            &schema_theme,
            &handler,
            crate::schema_ui::SchemaScope {
                plugin: &owner,
                view: "base-calendar",
            },
            &format!("base-{rel}"),
        );

        let mut main_col = div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(8.));
        if fields.date.starts_with("formula.") {
            main_col = main_col.child(div().text_size(px(12.)).text_color(c(t.text_faint)).child(
                format!(
                    "dateField「{}」是公式列：只读展示，不能拖拽改期/双击新建",
                    fields.date
                ),
            ));
        }
        if let Some(undo) = undo {
            let rel_undo = rel.to_string();
            main_col = main_col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(c(t.bg_secondary))
                    .border_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5))
                            .text_color(c(t.text_muted))
                            .child(undo.label.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("base-cal-undo-{rel}")))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(c(t.accent))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child("撤销")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.base_calendar_undo(&rel_undo);
                                cx.notify();
                            })),
                    ),
            );
        }
        main_col = main_col.child(calendar);

        let mut root = div()
            .id(SharedString::from(format!("base-calendar-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .child(main_col);

        if !undated.is_empty() {
            let mut side = div()
                .w(px(if embedded { 180. } else { 220. }))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border))
                .child(
                    div()
                        .text_size(px(self.ui_fs()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.text))
                        .child(format!("无日期（{}）", undated.len())),
                )
                .child(div().text_size(px(11.5)).text_color(c(t.text_faint)).child(
                    if pick.is_some() {
                        "已选中，点日历上的日期排期（Esc 取消）"
                    } else {
                        "拖到日历排期，或点选后再点日期"
                    },
                ));
            for &i in &undated {
                let note = &notes[i];
                let is_pick = pick.as_deref() == Some(note.rel_path.as_str());
                let rel_pick = rel.to_string();
                let note_pick = note.rel_path.clone();
                let chip = div()
                    .id(SharedString::from(format!(
                        "base-cal-undated-{rel}-{}",
                        note.rel_path
                    )))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(c(if is_pick { t.bg_active } else { t.bg_primary }))
                    .border_1()
                    .border_color(c(if is_pick { t.accent } else { t.border }))
                    .text_size(px(12.5))
                    .text_color(c(t.text))
                    .hover(|s| s.border_color(c(t.accent)))
                    .child(note.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.data.base_states.get_mut(&rel_pick) {
                            s.cal_schedule_pick = if is_pick {
                                None
                            } else {
                                Some(note_pick.clone())
                            };
                        }
                        cx.notify();
                    }));
                let chip = if fields.date.starts_with("formula.") {
                    chip
                } else {
                    crate::schema_drag::make_draggable(
                        chip,
                        crate::schema_drag::SchemaDrag::generic(
                            &owner,
                            serde_json::json!({"__baseUndated": note.rel_path}),
                            note.title.clone(),
                        ),
                        crate::schema_drag::DragEvents {
                            view_id: "base-calendar".to_string(),
                            start_event: String::new(),
                            end_event: String::new(),
                            handler: handler.clone(),
                        },
                        &schema_theme,
                    )
                };
                side = side.child(chip);
            }
            root = root.child(side);
        }
        root.into_any_element()
    }

    /// 应用一组属性写计划（Some 写值 / None 删除属性）。
    fn apply_cal_writes(
        &mut self,
        note_rel: &str,
        writes: &[(String, Option<String>)],
    ) -> Result<(), String> {
        for (field, value) in writes {
            match value {
                Some(v) => {
                    let ty = if v.contains('T') {
                        PropType::Datetime
                    } else {
                        PropType::Date
                    };
                    self.write_property(note_rel, field, ty, v)?;
                }
                None => self.delete_property(note_rel, field)?,
            }
        }
        Ok(())
    }

    pub fn base_calendar_undo(&mut self, rel: &str) {
        let undo = self
            .data
            .base_states
            .get_mut(rel)
            .and_then(|s| s.cal_undo.take());
        if let Some(undo) = undo {
            match self.apply_cal_writes(&undo.note_rel, &undo.writes) {
                Ok(()) => {
                    self.core.status_msg = format!("已撤销：{}", undo.label);
                }
                Err(e) => self.core.status_msg = format!("撤销失败：{e}"),
            }
        }
    }

    /// 日历组件事件：open/navigate/view/select/double/drop。
    pub fn base_calendar_event(
        &mut self,
        rel: &str,
        view_idx: usize,
        event: &str,
        payload: &serde_json::Value,
    ) {
        let get_str = |key: &str| {
            payload
                .get(key)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        };
        match event {
            "open" => {
                if let Some(entry) = get_str("entryId") {
                    let new_tab = payload
                        .get("modifiers")
                        .map(|m| {
                            m.get("control").and_then(|v| v.as_bool()).unwrap_or(false)
                                || m.get("platform").and_then(|v| v.as_bool()).unwrap_or(false)
                        })
                        .unwrap_or(false);
                    self.open_note_click(&entry, new_tab);
                }
            }
            "navigate" => {
                if let Some(anchor) = get_str("anchor") {
                    if let Some(s) = self.data.base_states.get_mut(rel) {
                        s.cal_anchor = Some(anchor);
                    }
                }
            }
            "view" => {
                if let Some(mode) = get_str("view") {
                    if let Some(s) = self.data.base_states.get_mut(rel) {
                        s.cal_mode = Some(mode.clone());
                    }
                    self.persist_base_view_mode(rel, view_idx, &mode);
                }
            }
            "select" => {
                let Some(date) = get_str("date") else { return };
                let pick = self.data.base_states.get_mut(rel).and_then(|s| {
                    s.cal_selected = Some(date.clone());
                    s.cal_schedule_pick.take()
                });
                if let Some(note_rel) = pick {
                    self.base_calendar_schedule(rel, view_idx, &note_rel, &date);
                }
            }
            "double" => {
                if let Some(date) = get_str("date") {
                    self.base_calendar_new_note(rel, view_idx, &date);
                }
            }
            "drop" => {
                let (Some(entry), Some(to)) = (get_str("entryId"), payload.get("to")) else {
                    return;
                };
                let to_start = to.get("start").and_then(|v| v.as_str()).unwrap_or("");
                let to_end = to.get("end").and_then(|v| v.as_str()).unwrap_or(to_start);
                match payload.get("from") {
                    Some(from) if !from.is_null() => {
                        let from_start = from.get("start").and_then(|v| v.as_str()).unwrap_or("");
                        let had_end = from
                            .get("hadEnd")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let from_end = if had_end {
                            from.get("end").and_then(|v| v.as_str())
                        } else {
                            None
                        };
                        self.base_calendar_reschedule(
                            rel, view_idx, &entry, from_start, from_end, to_start, to_end,
                        );
                    }
                    _ => self.base_calendar_schedule(rel, view_idx, &entry, to_start),
                }
            }
            _ => {}
        }
    }

    fn base_calendar_fields_for(
        &self,
        rel: &str,
        view_idx: usize,
    ) -> Option<(BaseDef, base::CalendarFields)> {
        let def = self.load_base_def(rel).ok()?;
        let view = def.views.get(view_idx)?.clone();
        let notes = self.note_data_all();
        let state = BaseUiState::default();
        let rows = self.base_rows(&def, &view, &state, &notes);
        let fields = base::calendar_fields(&def, &view, &notes, &rows)?;
        Some((def, fields))
    }

    fn base_calendar_reschedule(
        &mut self,
        rel: &str,
        view_idx: usize,
        note_rel: &str,
        from_start: &str,
        from_end: Option<&str>,
        to_start: &str,
        to_end: &str,
    ) {
        let Some((_, fields)) = self.base_calendar_fields_for(rel, view_idx) else {
            return;
        };
        let writes = match base::plan_reschedule(&fields, from_start, from_end, to_start, to_end) {
            Ok(w) => w,
            Err(e) => {
                self.core.status_msg = e;
                return;
            }
        };
        // 逆写：date 回原值；end 原有回原值、原无则删除拖拽新建的。
        let undo_writes: Vec<(String, Option<String>)> = writes
            .iter()
            .map(|(field, _)| {
                if *field == fields.date {
                    (field.clone(), Some(from_start.to_string()))
                } else {
                    (field.clone(), from_end.map(|e| e.to_string()))
                }
            })
            .collect();
        match self.apply_cal_writes(note_rel, &writes) {
            Ok(()) => {
                let label = format!("已将「{}」改期到 {}", index::title_of(note_rel), to_start);
                self.core.status_msg = label.clone();
                if let Some(s) = self.data.base_states.get_mut(rel) {
                    s.cal_undo = Some(CalUndo {
                        note_rel: note_rel.to_string(),
                        label,
                        writes: undo_writes,
                    });
                }
            }
            Err(e) => self.core.status_msg = format!("改期写回失败：{e}"),
        }
    }

    fn base_calendar_schedule(&mut self, rel: &str, view_idx: usize, note_rel: &str, day: &str) {
        let Some((_, fields)) = self.base_calendar_fields_for(rel, view_idx) else {
            return;
        };
        let writes = match base::plan_schedule(&fields, day) {
            Ok(w) => w,
            Err(e) => {
                self.core.status_msg = e;
                return;
            }
        };
        // 逆写：恢复原原始值（无日期行可能有非法文本），无则删除。
        let old_raw = self
            .core
            .index
            .note(note_rel)
            .and_then(|n| n.props.get(&fields.date).cloned())
            .map(|v| v.display())
            .filter(|v| !v.trim().is_empty());
        let undo_writes = vec![(fields.date.clone(), old_raw)];
        match self.apply_cal_writes(note_rel, &writes) {
            Ok(()) => {
                let label = format!("已将「{}」排期到 {}", index::title_of(note_rel), day);
                self.core.status_msg = label.clone();
                if let Some(s) = self.data.base_states.get_mut(rel) {
                    s.cal_undo = Some(CalUndo {
                        note_rel: note_rel.to_string(),
                        label,
                        writes: undo_writes,
                    });
                    s.cal_schedule_pick = None;
                }
            }
            Err(e) => self.core.status_msg = format!("排期写回失败：{e}"),
        }
    }

    /// 双击空白日新建笔记：落点 = filters 的 inFolder 文件夹
    /// （无则 .base 所在文件夹），带 dateField 日期属性。
    fn base_calendar_new_note(&mut self, rel: &str, view_idx: usize, date: &str) {
        let Some((def, fields)) = self.base_calendar_fields_for(rel, view_idx) else {
            return;
        };
        if fields.date.starts_with("formula.") {
            self.core.status_msg = format!(
                "dateField「{}」是公式列，不能双击新建带日期的笔记",
                fields.date
            );
            return;
        }
        let dir = base::filter_folder(&def).unwrap_or_else(|| {
            rel.rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default()
        });
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut n = 1;
        let mut note_rel = format!("{prefix}未命名.md");
        while self.core.index.entries.contains_key(&note_rel)
            || self.core.index.root.join(&note_rel).exists()
        {
            n += 1;
            note_rel = format!("{prefix}未命名 {n}.md");
        }
        let content = self.new_note_content(&index::title_of(&note_rel));
        if let Err(e) = vaultfs::atomic_write(&self.core.index.root, &note_rel, content.as_bytes())
        {
            self.core.status_msg = e;
            return;
        }
        self.record_self_write(&note_rel, &content);
        self.core.index.upsert_content(&note_rel, &content);
        let ty = if date.contains('T') {
            PropType::Datetime
        } else {
            PropType::Date
        };
        if let Err(e) = self.write_property(&note_rel, &fields.date, ty, date) {
            self.core.status_msg = format!("新建笔记日期写回失败：{e}");
            return;
        }
        self.emit_plugin_event("noteCreated", serde_json::json!({"path": note_rel}));
        self.open_note(&note_rel);
        self.start_tree_rename(note_rel.clone(), false);
        self.core.status_msg = format!(
            "已新建 {note_rel}（{}: {date}），输入名称后回车",
            fields.date
        );
    }

    /// 视图模式保守写回 .base（只改该视图 mode 行，未知键/注释保留；
    /// 文件中视图条目数与解析数不一致时跳过，避免写错视图）。
    fn persist_base_view_mode(&mut self, rel: &str, view_idx: usize, mode: &str) {
        let Ok(text) = std::fs::read_to_string(self.core.index.root.join(rel)) else {
            return;
        };
        let Ok(def) = self.load_base_def(rel) else {
            return;
        };
        let entries = text
            .lines()
            .skip_while(|l| !l.starts_with("views:"))
            .skip(1)
            .take_while(|l| l.trim().is_empty() || l.starts_with(char::is_whitespace))
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with("- ") || t == "-"
            })
            .count();
        if entries != def.views.len() {
            return;
        }
        if let Some(updated) = base::update_view_scalar(&text, view_idx, "mode", mode) {
            if updated != text
                && vaultfs::atomic_write(&self.core.index.root, rel, updated.as_bytes()).is_ok()
            {
                self.record_self_write(rel, &updated);
                self.core.index.upsert_other_file(rel);
            }
        }
    }

    /// Relation 编辑器候选（已按声明约束 + 查询过滤，排除自身）。
    fn relation_candidate_paths(&self, base_rel: &str) -> Vec<String> {
        let Some(edit) = self
            .data
            .base_states
            .get(base_rel)
            .and_then(|s| s.relation_edit.clone())
        else {
            return Vec::new();
        };
        let Ok(def) = self.load_base_def(base_rel) else {
            return Vec::new();
        };
        let notes = self.note_data_all();
        let mut scored: Vec<(i32, String)> = base::relation_candidates(&def, &edit.column, &notes)
            .into_iter()
            .map(|i| &notes[i])
            .filter(|n| n.rel_path != edit.note_rel)
            .filter_map(|n| {
                if edit.query.trim().is_empty() {
                    Some((0, n.rel_path.clone()))
                } else {
                    fuzzy_score(&edit.query, &n.title)
                        .or_else(|| fuzzy_score(&edit.query, &n.rel_path).map(|s| s - 20))
                        .map(|score| (score, n.rel_path.clone()))
                }
            })
            .collect();
        if !edit.query.trim().is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        scored.into_iter().take(50).map(|(_, p)| p).collect()
    }

    /// Toggle 一个 relation 目标并立即写回（与 Bool 格一致的即时写回；
    /// 点外关闭只是关闭，Esc 不回滚已写内容）。
    pub fn toggle_relation_target(&mut self, base_rel: &str, target_rel: &str) {
        let Some(edit) = self
            .data
            .base_states
            .get(base_rel)
            .and_then(|s| s.relation_edit.clone())
        else {
            return;
        };
        let mut selected = edit.selected.clone();
        if let Some(pos) = selected.iter().position(|p| p == target_rel) {
            selected.remove(pos);
        } else {
            selected.push(target_rel.to_string());
        }
        let yaml = properties::format_link_list(&selected);
        let result = if edit.note_rel.ends_with(".xml") {
            let items = selected
                .iter()
                .map(|p| {
                    format!(
                        "[[{}]]",
                        // .xml 目标保留扩展名消歧（同名 .md 优先规则）
                        p.strip_suffix(".md").unwrap_or(p)
                    )
                })
                .collect();
            self.write_qdoc_property(
                &edit.note_rel,
                &edit.column,
                Some(crate::qdoc::props::Value::List(items)),
            )
        } else {
            self.note_content(&edit.note_rel)
                .ok_or_else(|| format!("笔记不存在：{}", edit.note_rel))
                .and_then(|content| properties::set_property(&content, &edit.column, &yaml))
                .and_then(|updated| self.write_note_content(&edit.note_rel, &updated))
        };
        match result {
            Ok(()) => {
                if let Some(s) = self.data.base_states.get_mut(base_rel) {
                    if let Some(e) = &mut s.relation_edit {
                        e.selected = selected;
                    }
                    s.cell_cache.borrow_mut().clear();
                }
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    /// Relation 编辑器根 overlay（照 DatePicker popover 模式：
    /// scrim+panel 双 occlude、place_menu 锚定、点外/Esc 关闭）。
    pub fn render_relation_editor(
        &mut self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((base_rel, edit)) = self
            .data
            .base_states
            .iter()
            .find_map(|(rel, s)| s.relation_edit.clone().map(|e| (rel.clone(), e)))
        else {
            return Vec::new();
        };
        let t = self.theme();
        let candidates = self.relation_candidate_paths(&base_rel);
        let notes = self.note_data_all();
        let (x, y) =
            crate::menu::place_menu(edit.anchor_x, edit.anchor_y + 8., 320., 380., win_w, win_h);
        let base_close = base_rel.clone();
        let mut list = div()
            .id("base-relation-list")
            .flex()
            .flex_col()
            .max_h(px(280.))
            .overflow_y_scroll();
        if candidates.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(14.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child("没有可选笔记"),
            );
        }
        for (i, cand) in candidates.iter().enumerate() {
            let checked = edit.selected.contains(cand);
            let title = notes
                .iter()
                .find(|n| &n.rel_path == cand)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| cand.clone());
            let folder = notes
                .iter()
                .find(|n| &n.rel_path == cand)
                .map(|n| n.folder.clone())
                .unwrap_or_default();
            let base_toggle = base_rel.clone();
            let cand_toggle = cand.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("rel-cand-{cand}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .when(i == edit.index, |d| d.bg(c(t.bg_active)))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked, |d| d.bg(c(t.accent_deep)))
                            .when(!checked, |d| d.border_1().border_color(c(t.text_faint)))
                            .when(checked, |d| d.child(icon("check", 11., c(0xffffff)))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).text_color(c(t.text)).child(title))
                            .when(!folder.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(t.text_faint))
                                        .child(folder),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_relation_target(&base_toggle, &cand_toggle);
                        cx.notify();
                    })),
            );
        }
        let base_done = base_rel.clone();
        let base_clear = base_rel.clone();
        let selected_count = edit.selected.len();
        vec![
            overlay_scrim("base-relation-scrim")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(s) = this.data.base_states.get_mut(&base_close) {
                            s.relation_edit = None;
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            overlay_panel(cx)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(320.))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(c(t.bg_secondary))
                .border_1()
                .border_color(c(t.border))
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(9.))
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(icon("search", 13., c(t.text_faint)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(c(if edit.query.is_empty() {
                                    t.text_faint
                                } else {
                                    t.text
                                }))
                                .child(if edit.query.is_empty() {
                                    "搜索笔记…▏".to_string()
                                } else {
                                    format!("{}▏", edit.query)
                                }),
                        ),
                )
                .child(list)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.text_muted))
                                .child(format!("已选 {selected_count}")),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("rel-clear")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(c(t.text_muted))
                                .hover(|s| s.bg(c(t.bg_hover)))
                                .child("清空")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let selected = this
                                        .data
                                        .base_states
                                        .get(&base_clear)
                                        .and_then(|s| s.relation_edit.clone())
                                        .map(|e| e.selected)
                                        .unwrap_or_default();
                                    for target in selected {
                                        this.toggle_relation_target(&base_clear, &target);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("rel-done")
                                .px(px(10.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(c(t.accent_deep))
                                .text_size(px(12.5))
                                .text_color(c(0xffffff))
                                .child("完成")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.data.base_states.get_mut(&base_done) {
                                        s.relation_edit = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        ]
    }

    /// Embedded `![[x.base]]` in reading view: compact first-view table.
    pub fn render_embedded_base(&mut self, rel: &str, cx: &mut Context<Self>) -> Div {
        let t = self.theme();
        let def = match self.load_base_def(rel) {
            Ok(def) => def,
            Err(err) => {
                return div()
                    .mb(px(16.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(t.border))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_muted))
                    .child(format!("数据库 {rel} 定义有误：{err}"));
            }
        };
        let view = def.views[0].clone();
        let notes = self.note_data_all();
        // 嵌入日历需要锚点/模式状态，与主视图共用 base_states。
        self.data.base_states.entry(rel.to_string()).or_default();
        let state = BaseUiState::default();
        let rows = self.base_rows(&def, &view, &state, &notes);
        let rel_open = rel.to_string();
        div()
            .mb(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(t.border))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(7.))
                    .bg(c(t.bg_secondary))
                    .border_b_1()
                    .border_color(c(t.border))
                    .child(icon("database", 14., c(t.text_muted)))
                    .child(
                        div()
                            .id(SharedString::from(format!("embed-base-open-{rel}")))
                            .text_size(px(self.ui_fs()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(t.text))
                            .child(index::title_of(rel).trim_end_matches(".base").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_note(&rel_open);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(t.text_faint))
                            .child(format!("{} 条", rows.len())),
                    ),
            )
            .child(match view.kind {
                ViewKind::Calendar => {
                    self.render_base_calendar(rel, 0, &def, &view, &notes, &rows, true, cx)
                }
                ViewKind::Cards => self.render_base_cards(rel, &def, &view, &notes, &rows, cx),
                ViewKind::Board => self.render_base_board(rel, &def, &view, &notes, &rows, cx),
                ViewKind::Table => {
                    self.render_base_table(rel, &def, &view, &notes, &rows, true, cx)
                }
            })
    }
}

impl AppView {
    // ---------------------------------------------------------------
    // Attachments panel + preview
    // ---------------------------------------------------------------

    pub fn asset_refs(&self) -> BTreeMap<String, Vec<String>> {
        let notes: Vec<(String, String)> = self
            .core
            .index
            .entries
            .values()
            .filter_map(|n| n.content.clone().map(|c| (n.rel_path.clone(), c)))
            .collect();
        let atts: Vec<String> = self
            .core
            .index
            .attachments
            .iter()
            .map(|a| a.rel_path.clone())
            .collect();
        reference_map(&notes, &atts)
    }

    pub fn render_assets_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let refs = self.asset_refs();
        let kinds: [(Option<AssetKind>, &str); 6] = [
            (None, "全部"),
            (Some(AssetKind::Image), "图片"),
            (Some(AssetKind::Pdf), "PDF"),
            (Some(AssetKind::Audio), "音频"),
            (Some(AssetKind::Video), "视频"),
            (Some(AssetKind::Other), "其他"),
        ];
        let mut chips = div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .px(px(10.))
            .py(px(8.))
            .flex_none();
        for (kind, label) in kinds {
            let active = self.data.asset_filter == kind;
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("asset-chip-{label}")))
                    .px(px(9.))
                    .py(px(3.))
                    .rounded_full()
                    .when(active, |d| d.bg(c(t.accent_deep)))
                    .when(!active, |d| d.bg(c(t.bg_hover)))
                    .text_size(px(12.))
                    .text_color(c(if active { 0xffffff } else { t.text_muted }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.data.asset_filter = kind;
                        cx.notify();
                    })),
            );
        }
        let filtered: Vec<_> = self
            .core
            .index
            .attachments
            .iter()
            .filter(|a| self.data.asset_filter.map(|k| k == a.kind).unwrap_or(true))
            .cloned()
            .collect();
        let mut grid = div()
            .id("assets-grid")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(10.))
            .pb(px(12.))
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .content_start();
        if filtered.is_empty() {
            grid = grid.child(
                div()
                    .py(px(16.))
                    .text_size(px(self.ui_fs()))
                    .text_color(c(t.text_faint))
                    .child("暂无附件。粘贴或拖入图片即可存入附件文件夹。"),
            );
        }
        for att in &filtered {
            let ref_count = refs.get(&att.rel_path).map(|v| v.len()).unwrap_or(0);
            let selected = self.data.asset_selected.as_deref() == Some(att.rel_path.as_str());
            let rel_click = att.rel_path.clone();
            let thumb: AnyElement = if att.kind == AssetKind::Image {
                img(self.core.index.root.join(&att.rel_path))
                    .w(px(104.))
                    .h(px(72.))
                    .rounded(px(6.))
                    .into_any_element()
            } else {
                div()
                    .w(px(104.))
                    .h(px(72.))
                    .rounded(px(6.))
                    .bg(c(t.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        match att.kind {
                            AssetKind::Pdf => "file",
                            AssetKind::Audio => "music",
                            AssetKind::Video => "video",
                            _ => "paperclip",
                        },
                        26.,
                        c(t.text_faint),
                    ))
                    .into_any_element()
            };
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("asset-{}", att.rel_path)))
                    .w(px(112.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .when(selected, |d| {
                        d.bg(c(t.bg_active)).border_1().border_color(c(t.accent))
                    })
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(thumb)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(t.text))
                            .child(att.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(t.text_faint))
                                    .child(format_size(att.size)),
                            )
                            .child(if ref_count == 0 {
                                div()
                                    .px(px(5.))
                                    .rounded_full()
                                    .bg(rgb(0xe8a13a).opacity(0.18))
                                    .text_size(px(10.5))
                                    .text_color(c(0xe8a13a))
                                    .child("未引用")
                            } else {
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(t.text_faint))
                                    .child(format!("{ref_count} 处引用"))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.data.asset_selected = Some(rel_click.clone());
                        cx.notify();
                    })),
            );
        }
        let mut panel = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(chips)
            .child(grid);
        if let Some(sel) = &self.data.asset_selected {
            if let Some(att) = self
                .core
                .index
                .attachments
                .iter()
                .find(|a| &a.rel_path == sel)
                .cloned()
            {
                panel = panel.child(self.render_asset_detail(&att, &refs, cx));
            }
        }
        panel.into_any_element()
    }

    fn render_asset_detail(
        &self,
        att: &crate::assets::Attachment,
        refs: &BTreeMap<String, Vec<String>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        let rel = att.rel_path.clone();
        let referenced_by = refs.get(&rel).cloned().unwrap_or_default();
        let mut detail = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(12.))
            .border_t_1()
            .border_color(c(t.border))
            .bg(c(t.bg_secondary));
        if att.kind == AssetKind::Image {
            detail = detail.child(
                img(self.core.index.root.join(&rel))
                    .w_full()
                    .h(px(150.))
                    .rounded(px(8.)),
            );
        }
        detail = detail
            .child(
                div()
                    .text_size(px(self.ui_fs()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child(att.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(c(t.text_faint))
                    .child(format!(
                        "{} · {} · {}",
                        att.kind.label_cn(),
                        format_size(att.size),
                        rel
                    )),
            );
        if referenced_by.is_empty() {
            detail = detail.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(0xe8a13a))
                    .child("未被任何笔记引用"),
            );
        } else {
            detail = detail.child(
                div()
                    .text_size(px(12.))
                    .text_color(c(t.text_muted))
                    .child(format!("被 {} 篇笔记引用：", referenced_by.len())),
            );
            for note_rel in &referenced_by {
                let note_rel = note_rel.clone();
                detail = detail.child(
                    div()
                        .id(SharedString::from(format!("asset-ref-{note_rel}")))
                        .text_size(px(12.5))
                        .text_color(c(t.accent))
                        .child(index::title_of(&note_rel))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(&note_rel);
                            cx.notify();
                        })),
                );
            }
        }
        // Rename inline editor.
        if let Some((edit_rel, buffer)) = &self.data.asset_edit {
            if edit_rel == &rel {
                detail = detail.child(
                    div()
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(c(t.bg_hover))
                        .border_1()
                        .border_color(c(t.accent))
                        .text_size(px(self.ui_fs()))
                        .text_color(c(t.text))
                        .child(format!("{buffer}▏")),
                );
            }
        }
        let rel_open = rel.clone();
        let rel_rename = rel.clone();
        let name_rename = att.name.clone();
        let rel_del = rel.clone();
        let ref_count = referenced_by.len();
        detail.child(
            div()
                .flex()
                .gap(px(6.))
                .mt(px(4.))
                .child(self.data_button("asset-open", "打开", false, cx, move |this, cx| {
                    this.open_note(&rel_open);
                    cx.notify();
                }))
                .child(self.data_button("asset-rename", "重命名", false, cx, move |this, cx| {
                    this.set_active_input(ActiveInput::AssetRename);
                    this.data.asset_edit = Some((rel_rename.clone(), name_rename.clone()));
                    cx.notify();
                }))
                .child(self.data_button("asset-del", "删除", true, cx, move |this, cx| {
                    this.overlays.confirm = Some(ConfirmState {
                        title: "删除附件？".into(),
                        body: format!(
                            "「{rel_del}」将移入 Vault 的 .trash。当前有 {ref_count} 篇笔记引用它，删除后这些引用会失效。"
                        ),
                        confirm_label: "删除".into(),
                        action: ConfirmAction::DeleteAsset(rel_del.clone()),
                    });
                    cx.notify();
                })),
        )
    }

    pub fn data_button(
        &self,
        id: &str,
        label: &str,
        danger: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id.to_string()))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(c(t.bg_hover))
            .hover(|s| s.bg(c(t.bg_active)))
            .text_size(px(12.5))
            .text_color(c(if danger { 0xe5534b } else { t.text }))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
    }

    /// Attachment opened as a tab: image preview / file info page.
    pub fn render_asset_tab(&self, rel: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme();
        let att = self
            .core
            .index
            .attachments
            .iter()
            .find(|a| a.rel_path == rel)
            .cloned();
        let Some(att) = att else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(t.text_faint))
                .child("附件不存在")
                .into_any_element();
        };
        let rel_open = rel.to_string();
        div()
            .id(SharedString::from(format!("asset-tab-{rel}")))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .p(px(28.))
            .child(if att.kind == AssetKind::Image {
                img(self.core.index.root.join(rel))
                    .max_w(px(760.))
                    .w_full()
                    .rounded(px(8.))
                    .into_any_element()
            } else {
                div()
                    .size(px(96.))
                    .rounded(px(16.))
                    .bg(c(t.bg_secondary))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        match att.kind {
                            AssetKind::Pdf => "file",
                            AssetKind::Audio => "music",
                            AssetKind::Video => "video",
                            _ => "paperclip",
                        },
                        44.,
                        c(t.text_faint),
                    ))
                    .into_any_element()
            })
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.text))
                    .child(att.name.clone()),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child(format!(
                        "{} · {} · {}",
                        att.kind.label_cn(),
                        format_size(att.size),
                        rel
                    )),
            )
            .child(self.data_button(
                "asset-tab-open",
                "使用默认应用打开",
                false,
                cx,
                move |this, cx| {
                    this.run_menu_action(
                        MenuAction::OpenDefault {
                            rel: rel_open.clone(),
                        },
                        cx,
                    );
                    cx.notify();
                },
            ))
            .into_any_element()
    }

    /// Rename an attachment and rewrite references in every note.
    pub fn rename_asset(&mut self, old_rel: &str, new_name: &str) {
        let new_name = new_name.trim();
        if new_name.is_empty() || new_name.contains('/') || new_name.contains('\\') {
            self.core.status_msg = "附件名不合法".into();
            return;
        }
        let dir = old_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let new_rel = if dir.is_empty() {
            new_name.to_string()
        } else {
            format!("{dir}/{new_name}")
        };
        if new_rel == old_rel {
            return;
        }
        if self.core.index.contains_file(&new_rel) {
            self.core.status_msg = format!("已存在同名文件：{new_rel}");
            return;
        }
        let from = self.core.index.root.join(old_rel);
        let to = self.core.index.root.join(&new_rel);
        if let Err(e) = std::fs::rename(&from, &to) {
            self.core.status_msg = format!("重命名失败：{e}");
            return;
        }
        self.core.index.remove_other_file(old_rel);
        self.core.index.upsert_other_file(&new_rel);
        // Rewrite references (only notes that reference it).
        let refs = self.asset_refs();
        let mut updated = 0;
        if let Some(notes) = refs.get(old_rel) {
            for note_rel in notes.clone() {
                if note_rel.ends_with(".xml") {
                    // 富文档图片源在块树里：按文件名匹配改写，
                    // 保留相对路径形态。
                    self.qdoc_save(&note_rel);
                    if let Ok(xml) = std::fs::read_to_string(self.core.index.root.join(&note_rel)) {
                        let old_name = old_rel.rsplit('/').next().unwrap_or(old_rel).to_string();
                        let new_name = new_rel.rsplit('/').next().unwrap_or(&new_rel).to_string();
                        let map = |src: &str| -> Option<String> {
                            let name = src.rsplit('/').next().unwrap_or(src);
                            if name == old_name {
                                Some(format!("{}{}", &src[..src.len() - name.len()], new_name))
                            } else {
                                None
                            }
                        };
                        if let Some(new_xml) = crate::qdoc_index::rewrite_sources_xml(&xml, &map) {
                            if vaultfs::atomic_write(
                                &self.core.index.root,
                                &note_rel,
                                new_xml.as_bytes(),
                            )
                            .is_ok()
                            {
                                self.record_self_write(&note_rel, &new_xml);
                                self.core.index.upsert_content(&note_rel, &new_xml);
                                self.qdoc_reload(&note_rel);
                                updated += 1;
                            }
                        }
                    }
                    continue;
                }
                if let Some(content) = self.note_content(&note_rel) {
                    let rewritten = crate::assets::rewrite_asset_refs(&content, old_rel, &new_rel);
                    if rewritten != content
                        && self.write_note_content(&note_rel, &rewritten).is_ok()
                    {
                        updated += 1;
                    }
                }
            }
        }
        // Tabs + selection follow.
        self.rename_open_refs(old_rel, &new_rel);
        if self.data.asset_selected.as_deref() == Some(old_rel) {
            self.data.asset_selected = Some(new_rel.clone());
        }
        self.persist_workspace();
        self.core.status_msg = format!("已重命名为 {new_rel}，更新 {updated} 篇笔记的引用");
    }

    pub fn delete_asset(&mut self, rel: &str) {
        let trash_rel = format!(".trash/{}", rel.rsplit('/').next().unwrap_or(rel));
        let mut target = trash_rel.clone();
        let mut n = 1;
        while self.core.index.root.join(&target).exists() {
            n += 1;
            target = format!("{trash_rel}.{n}");
        }
        let _ = vaultfs::create_dir(&self.core.index.root, ".trash");
        match vaultfs::rename(&self.core.index.root, rel, &target) {
            Ok(()) => {
                self.core.index.remove_other_file(rel);
                if self.data.asset_selected.as_deref() == Some(rel) {
                    self.data.asset_selected = None;
                }
                self.core.status_msg = format!("已将 {rel} 移入 .trash");
            }
            Err(e) => self.core.status_msg = e,
        }
    }
}

impl AppView {
    // ---------------------------------------------------------------
    // CSV import
    // ---------------------------------------------------------------

    pub fn open_csv_import(&mut self, cx: &mut Context<Self>) {
        self.data.csv = Some(CsvUi::new());
        // Native file picker when the platform offers one; the path
        // input in the dialog is the fallback (and stays editable).
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 CSV 文件".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.first() {
                    let path = path.to_string_lossy().into_owned();
                    let _ = this.update(cx, |this, cx| {
                        if let Some(csv) = &mut this.data.csv {
                            csv.path = path;
                        }
                        this.csv_load_preview();
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn csv_load_preview(&mut self) {
        let Some(csv) = &mut self.data.csv else {
            return;
        };
        let path = csv.path.trim().to_string();
        if path.is_empty() {
            csv.error = Some("先选择或输入 CSV 文件路径".into());
            return;
        }
        // Accept absolute paths and vault-relative paths.
        let abs = if std::path::Path::new(&path).is_absolute() {
            std::path::PathBuf::from(&path)
        } else {
            self.core.index.root.join(&path)
        };
        match std::fs::read_to_string(&abs) {
            Ok(text) => match csv_import::parse_csv(&text) {
                Ok(table) => {
                    csv.roles = csv_import::guess_roles(&table.headers);
                    csv.table = Some(table);
                    csv.error = None;
                    csv.report = None;
                }
                Err(e) => csv.error = Some(e),
            },
            Err(e) => csv.error = Some(format!("读取失败：{e}")),
        }
    }

    pub fn csv_run_import(&mut self) {
        let Some(csv) = &self.data.csv else { return };
        let Some(table) = &csv.table else {
            return;
        };
        let plan = csv_import::ImportPlan {
            folder: csv.folder.trim().trim_matches('/').to_string(),
            roles: csv.roles.clone(),
        };
        let existing: BTreeSet<String> = self.core.index.entries.keys().cloned().collect();
        let (notes, report) = csv_import::plan_import(table, &plan, &existing);
        let mut created = 0;
        let mut failures = Vec::new();
        for note in &notes {
            match vaultfs::atomic_write(
                &self.core.index.root,
                &note.rel_path,
                note.content.as_bytes(),
            ) {
                Ok(()) => {
                    self.record_self_write(&note.rel_path, &note.content);
                    self.core
                        .index
                        .upsert_content(&note.rel_path, &note.content);
                    created += 1;
                }
                Err(e) => failures.push(format!("{}：{e}", note.rel_path)),
            }
        }
        let mut text = format!("已导入 {created} 篇笔记");
        if !report.skipped.is_empty() {
            text.push_str(&format!(
                "，跳过 {} 行（{}）",
                report.skipped.len(),
                report
                    .skipped
                    .iter()
                    .take(3)
                    .map(|(row, why)| format!("第{row}行 {why}"))
                    .collect::<Vec<_>>()
                    .join("；")
            ));
        }
        if !failures.is_empty() {
            text.push_str(&format!("，失败：{}", failures.join("；")));
        }
        if let Some(csv) = &mut self.data.csv {
            csv.report = Some(text.clone());
        }
        self.core.status_msg = text;
    }

    pub fn render_csv_dialog(
        &self,
        _win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let csv = self.data.csv.as_ref()?;
        let t = self.theme();
        let mut body =
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(20.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("upload", 18., c(t.accent)))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child("导入 CSV"),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("csv-close")
                                .child(icon("x", 16., c(t.text_muted)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.data.csv = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().text_size(px(12.5)).text_color(c(t.text_muted)).child(
                    "每行生成一篇笔记：标题列作文件名，属性列写入 frontmatter，正文列作正文。",
                ));
        // Path row
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(self.csv_input(
                    "csv-path",
                    &csv.path,
                    "CSV 文件路径（或用选择文件）",
                    csv.focus == CsvFocus::Path,
                    cx,
                    CsvFocus::Path,
                ))
                .child(
                    self.data_button("csv-pick", "选择文件…", false, cx, |this, cx| {
                        this.open_csv_import(cx);
                        cx.notify();
                    }),
                )
                .child(
                    self.data_button("csv-preview", "预览", false, cx, |this, cx| {
                        this.csv_load_preview();
                        cx.notify();
                    }),
                ),
        );
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(84.))
                        .flex_none()
                        .text_size(px(12.5))
                        .text_color(c(t.text_muted))
                        .child("目标文件夹"),
                )
                .child(self.csv_input(
                    "csv-folder",
                    &csv.folder,
                    "留空 = Vault 根目录",
                    csv.focus == CsvFocus::Folder,
                    cx,
                    CsvFocus::Folder,
                )),
        );
        if let Some(err) = &csv.error {
            body = body.child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .bg(rgb(0xe5534b).opacity(0.12))
                    .text_size(px(12.5))
                    .text_color(c(0xe5534b))
                    .child(err.clone()),
            );
        }
        if let Some(table) = &csv.table {
            body = body.child(div().text_size(px(12.5)).text_color(c(t.text_muted)).child(
                format!(
                    "共 {} 行、{} 列。点击每列右侧按钮切换映射：",
                    table.rows.len(),
                    table.headers.len()
                ),
            ));
            let mut mapping = div().flex().flex_col().gap(px(4.));
            for (i, header) in table.headers.iter().enumerate() {
                let role_label = match csv.roles.get(i) {
                    Some(ColumnRole::Title) => "标题".to_string(),
                    Some(ColumnRole::Body) => "正文".to_string(),
                    Some(ColumnRole::Ignore) => "忽略".to_string(),
                    Some(ColumnRole::Property(name)) => format!("属性 · {name}"),
                    None => "属性".to_string(),
                };
                let sample = table
                    .rows
                    .first()
                    .and_then(|r| r.get(i))
                    .cloned()
                    .unwrap_or_default();
                mapping = mapping.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(c(t.bg_secondary))
                        .child(
                            div()
                                .w(px(130.))
                                .flex_none()
                                .text_size(px(self.ui_fs()))
                                .text_color(c(t.text))
                                .child(header.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.))
                                .text_color(c(t.text_faint))
                                .child(sample),
                        )
                        .child(self.data_button(
                            &format!("csv-role-{i}"),
                            &role_label,
                            false,
                            cx,
                            move |this, cx| {
                                if let Some(csv) = &mut this.data.csv {
                                    if let Some(role) = csv.roles.get_mut(i) {
                                        *role = match role {
                                            ColumnRole::Title => ColumnRole::Property(
                                                csv.table
                                                    .as_ref()
                                                    .and_then(|t| t.headers.get(i).cloned())
                                                    .unwrap_or_default(),
                                            ),
                                            ColumnRole::Property(_) => ColumnRole::Body,
                                            ColumnRole::Body => ColumnRole::Ignore,
                                            ColumnRole::Ignore => ColumnRole::Title,
                                        };
                                    }
                                }
                                cx.notify();
                            },
                        )),
                );
            }
            body = body.child(mapping);
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.data_button("csv-cancel", "取消", false, cx, |this, cx| {
                            this.data.csv = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("csv-import-run")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(c(t.accent_deep))
                            .hover(|s| s.opacity(0.88))
                            .text_size(px(self.ui_fs()))
                            .text_color(c(0xffffff))
                            .child(format!("导入 {} 行", table.rows.len()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.csv_run_import();
                                cx.notify();
                            })),
                    ),
            );
        }
        if let Some(report) = &csv.report {
            body = body.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(rgb(t.accent).opacity(0.12))
                    .text_size(px(12.5))
                    .text_color(c(t.text))
                    .child(report.clone()),
            );
        }
        Some(
            overlay_scrim("csv-scrim")
                .bg(rgb(0x000000).opacity(t.scrim))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.data.csv = None;
                        cx.notify();
                    }),
                )
                .child(
                    overlay_panel(cx)
                        .id("csv-dialog")
                        .w(px(560.))
                        .max_h(px(win_h - 80.))
                        .overflow_y_scroll()
                        .rounded(px(12.))
                        .bg(c(t.modal_bg))
                        .border_1()
                        .border_color(c(t.modal_border))
                        .shadow_lg()
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn csv_input(
        &self,
        id: &str,
        value: &str,
        placeholder: &str,
        focused: bool,
        cx: &mut Context<Self>,
        focus: CsvFocus,
    ) -> Stateful<Div> {
        let t = self.theme();
        div()
            .id(SharedString::from(id.to_string()))
            .flex_1()
            .min_w(px(0.))
            .px(px(9.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(c(t.bg_secondary))
            .border_1()
            .border_color(c(if focused { t.accent } else { t.border }))
            .text_size(px(self.ui_fs()))
            .text_color(c(if value.is_empty() {
                t.text_faint
            } else {
                t.text
            }))
            .child(if value.is_empty() {
                placeholder.to_string()
            } else if focused {
                format!("{value}▏")
            } else {
                value.to_string()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(csv) = &mut this.data.csv {
                    csv.focus = focus;
                }
                cx.notify();
            }))
    }
}

impl AppView {
    // ---------------------------------------------------------------
    // Embeds, paste/drop attachments, new base
    // ---------------------------------------------------------------

    /// Render a standalone embed/image block in reading view.
    pub fn render_embed(
        &mut self,
        target: &str,
        width: Option<f32>,
        from_rel: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme();
        if target.starts_with("http://") || target.starts_with("https://") {
            return div()
                .mb(px(14.))
                .text_size(px(self.ui_fs()))
                .text_color(c(t.accent))
                .child(target.to_string());
        }
        let Some(resolved) = self.core.index.resolve_asset(target, from_rel) else {
            // Note embed or missing file.
            if let Some(note_rel) = self.core.index.resolve_link(target, from_rel) {
                let title = index::title_of(&note_rel);
                return div()
                    .mb(px(14.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(t.border))
                    .child(
                        div()
                            .id(SharedString::from(format!("embed-note-{note_rel}")))
                            .text_size(px(13.5))
                            .text_color(c(t.accent))
                            .child(format!("嵌入笔记：{title}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_note(&note_rel);
                                cx.notify();
                            })),
                    );
            }
            return div()
                .mb(px(14.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(t.border))
                .text_size(px(self.ui_fs()))
                .text_color(c(t.text_faint))
                .child(format!("找不到嵌入文件：{target}"));
        };
        if resolved.ends_with(".base") {
            return self.render_embedded_base(&resolved, cx);
        }
        if resolved.ends_with(".sqlite") {
            // Editable, like the .base embed: same shared grid,
            // writes land in the .sqlite file.
            return div()
                .mb(px(16.))
                .child(self.render_qbase_embed(&resolved, None, None, 420., cx));
        }
        if AssetKind::from_path(&resolved) == AssetKind::Image {
            let w = width.unwrap_or(640.).min(760.);
            return div().mb(px(14.)).child(
                img(self.core.index.root.join(&resolved))
                    .w(px(w))
                    .max_w_full()
                    .rounded(px(8.)),
            );
        }
        let rel_open = resolved.clone();
        div()
            .mb(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(t.border))
            .child(icon("paperclip", 16., c(t.text_muted)))
            .child(
                div()
                    .id(SharedString::from(format!("embed-file-{resolved}")))
                    .text_size(px(13.5))
                    .text_color(c(t.accent))
                    .child(resolved.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_note(&rel_open);
                        cx.notify();
                    })),
            )
    }

    /// Configured attachment folder (设置→文件与链接), vault-relative.
    pub(crate) fn attachment_folder(&self) -> String {
        let folder = self
            .core
            .settings
            .attachment_folder
            .trim()
            .trim_matches('/')
            .to_string();
        if folder.is_empty() || folder.split('/').any(|p| p == "..") {
            "附件".to_string()
        } else {
            folder
        }
    }

    /// Write bytes into the attachment folder under a collision-free
    /// name; returns the vault-relative path.
    pub(crate) fn save_attachment(
        &mut self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<String, String> {
        let folder = self.attachment_folder();
        let root = self.core.index.root.clone();
        let rel =
            crate::image_ops::unique_attachment_rel(&folder, file_name, |r| root.join(r).exists());
        vaultfs::atomic_write(&root, &rel, bytes).map_err(|e| format!("保存附件失败：{e}"))?;
        self.core.index.upsert_other_file(&rel);
        Ok(rel)
    }

    /// Validate + normalize clipboard image bytes (format sniffed,
    /// TIFF/BMP re-encoded to PNG, size/pixel caps) and store them
    /// as a timestamped attachment. Returns the vault-relative path.
    pub(crate) fn save_pasted_image(&mut self, bytes: &[u8]) -> Result<String, String> {
        let (bytes, ext) = crate::image_ops::prepare_for_vault(bytes)?;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let name = crate::assets::pasted_image_name(secs, ext);
        // pasted_image_name includes its own attachments/ prefix; keep
        // only the file name and use the configured folder.
        let file = name.rsplit('/').next().unwrap_or(&name).to_string();
        self.save_attachment(&file, &bytes)
    }

    /// .md paste: save the clipboard image and insert ![[..]] at the
    /// cursor. Returns true if handled (false: status explains why).
    pub fn insert_attachment_bytes(&mut self, bytes: &[u8]) -> bool {
        match self.save_pasted_image(bytes) {
            Ok(rel) => {
                let link = format!("![[{}]]", rel.rsplit('/').next().unwrap_or(&rel));
                self.insert_text_at_cursor(&link);
                self.core.status_msg = format!("已存入附件 {rel}");
                true
            }
            Err(e) => {
                self.core.status_msg = e;
                false
            }
        }
    }

    pub fn insert_text_at_cursor(&mut self, text: &str) {
        let Some(rel) = self.active_rel() else { return };
        if !rel.ends_with(".md") {
            return;
        }
        let leaf = self.space.focused_leaf;
        if self.mode_of(leaf) == EditorMode::Reading {
            self.set_mode(leaf, EditorMode::LivePreview);
        }
        self.ensure_editor(leaf, &rel);
        if let Some(ed) = self.edit.editors.get_mut(&(leaf, rel.clone())) {
            ed.insert_text(text);
        }
    }

    /// Dropped external files (GPUI ExternalPaths): images are
    /// validated and inserted where the user is looking — image
    /// blocks in a 富文档, ![[..]] in a .md; other files land in
    /// the attachment folder with a link / file block. A dropped
    /// .md is copied into the vault root and opened.
    pub fn handle_dropped_files(&mut self, paths: &[std::path::PathBuf]) {
        const MAX_DROP_BYTES: u64 = 100 * 1024 * 1024;
        // Attachment editor open: dropped files go into that cell.
        // (GPUI drop dispatch is innermost-first and consumes the
        // drag, so panel/cell handlers win when hit; this root
        // handler only sees drops elsewhere, e.g. on the scrim.)
        if let Some((rel, edit)) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(r, s)| s.attach_edit.clone().map(|e| (r.clone(), e)))
        {
            self.qbase_attach_add_paths(&rel, edit.rec, edit.fid, paths);
            return;
        }
        // Form attachment control focused (leaf or embedded form):
        // drops elsewhere still draft into it; the control's own
        // drop handler wins when hit directly.
        if let Some((rel, vid, fid)) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(r, s)| s.form_attach_focus.map(|(vid, fid)| (r.clone(), vid, fid)))
        {
            self.qbase_form_attach_add_paths(&rel, vid, fid, paths);
            return;
        }
        if self
            .active_rel()
            .map(|r| r.ends_with(".sqlite"))
            .unwrap_or(false)
        {
            // On a 多维表, drops land via the attachment cell/panel
            // handlers; anywhere else is a no-op with a hint.
            self.core.status_msg = "把文件拖到附件单元格或表单附件控件上添加".into();
            return;
        }
        let qdoc_rel = self.active_rel().filter(|r| r.ends_with(".xml"));
        let mut qdoc_blocks: Vec<crate::qdoc::model::Block> = Vec::new();
        let mut inserted = 0;
        let mut rejected: Option<String> = None;
        for path in paths {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > MAX_DROP_BYTES {
                rejected = Some(format!("{name} 过大（上限 100 MB），未导入"));
                continue;
            }
            if name.ends_with(".md") {
                if let Ok(bytes) = std::fs::read(path) {
                    if vaultfs::atomic_write(&self.core.index.root, &name, &bytes).is_ok() {
                        let content = String::from_utf8_lossy(&bytes).into_owned();
                        self.core.index.upsert_content(&name, &content);
                        self.open_note(&name);
                        inserted += 1;
                    }
                }
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            if crate::image_ops::sniff(&bytes).is_some() {
                // Image: same validation/normalize as paste, but the
                // dropped file keeps its own name (ext follows the
                // sniffed/stored format, not the claimed one).
                match crate::image_ops::prepare_for_vault(&bytes) {
                    Ok((stored, ext)) => {
                        let stem = name
                            .rsplit_once('.')
                            .map(|(s, _)| s)
                            .unwrap_or(&name)
                            .to_string();
                        match self.save_attachment(&format!("{stem}.{ext}"), &stored) {
                            Ok(rel) => {
                                if qdoc_rel.is_some() {
                                    qdoc_blocks.push(crate::qdoc_ui::image_block(&rel));
                                } else {
                                    let link =
                                        format!("![[{}]]", rel.rsplit('/').next().unwrap_or(&rel));
                                    self.insert_text_at_cursor(&link);
                                }
                                inserted += 1;
                            }
                            Err(e) => rejected = Some(e),
                        }
                    }
                    Err(e) => rejected = Some(e),
                }
                continue;
            }
            match self.save_attachment(&name, &bytes) {
                Ok(rel) => {
                    if qdoc_rel.is_some() {
                        qdoc_blocks.push(crate::qdoc_ui::file_block(&rel, &name));
                    } else {
                        let link = format!("![[{}]]", rel.rsplit('/').next().unwrap_or(&rel));
                        self.insert_text_at_cursor(&link);
                    }
                    inserted += 1;
                }
                Err(e) => rejected = Some(e),
            }
        }
        if let (Some(rel), false) = (&qdoc_rel, qdoc_blocks.is_empty()) {
            self.qdoc_insert_blocks(rel, qdoc_blocks);
        }
        if inserted > 0 {
            self.core.status_msg = format!("已导入 {inserted} 个文件");
        } else if let Some(e) = rejected {
            self.core.status_msg = e;
        }
    }

    pub fn new_base(&mut self) {
        let mut n = 1;
        let mut rel = "未命名数据库.base".to_string();
        while self.core.index.root.join(&rel).exists() {
            n += 1;
            rel = format!("未命名数据库 {n}.base");
        }
        match vaultfs::atomic_write(
            &self.core.index.root,
            &rel,
            base::sample_base_yaml().as_bytes(),
        ) {
            Ok(()) => {
                self.core.index.upsert_other_file(&rel);
                self.open_note(&rel);
                self.core.status_msg = format!("已新建数据库 {rel}");
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    // ---------------------------------------------------------------
    // Keyboard for inline data editors. Returns true when consumed.
    // ---------------------------------------------------------------

    pub fn data_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let secondary = ks.modifiers.control || ks.modifiers.platform;
        // qbase first: it only consumes while a cell edit is in
        // flight, which inside a qdoc DataTable embed must win
        // over the block editor's keyboard.
        if self.qbase_key(ks, cx) {
            return true;
        }
        if self.qdoc_key(ks, cx) {
            return true;
        }
        // 日历无日期点选排期：Esc 取消
        if ks.key == "escape"
            && self
                .data
                .base_states
                .values()
                .any(|s| s.cal_schedule_pick.is_some())
        {
            for s in self.data.base_states.values_mut() {
                s.cal_schedule_pick = None;
            }
            cx.notify();
            return true;
        }
        // CSV dialog inputs
        if self.data.csv.is_some() {
            match ks.key.as_str() {
                "escape" => self.data.csv = None,
                "enter" => {
                    let has_table = self
                        .data
                        .csv
                        .as_ref()
                        .map(|c| c.table.is_some())
                        .unwrap_or(false);
                    if has_table {
                        self.csv_run_import();
                    } else {
                        self.csv_load_preview();
                    }
                }
                "tab" => {
                    if let Some(csv) = &mut self.data.csv {
                        csv.focus = match csv.focus {
                            CsvFocus::Path => CsvFocus::Folder,
                            CsvFocus::Folder => CsvFocus::Path,
                        };
                    }
                }
                "backspace" => {
                    if let Some(csv) = &mut self.data.csv {
                        match csv.focus {
                            CsvFocus::Path => {
                                csv.path.pop();
                            }
                            CsvFocus::Folder => {
                                csv.folder.pop();
                            }
                        }
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some(csv) = &mut self.data.csv {
                                match csv.focus {
                                    CsvFocus::Path => csv.path.push_str(ch),
                                    CsvFocus::Folder => csv.folder.push_str(ch),
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        // Attachment rename
        if self.data.asset_edit.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.data.asset_edit = None;
                    self.edit.active_input = ActiveInput::None;
                }
                "enter" => {
                    if let Some((rel, buffer)) = self.data.asset_edit.take() {
                        self.rename_asset(&rel, &buffer);
                    }
                }
                "backspace" => {
                    if let Some((_, buffer)) = &mut self.data.asset_edit {
                        buffer.pop();
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some((_, buffer)) = &mut self.data.asset_edit {
                                buffer.push_str(ch);
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        // Property inline edit
        if self.data.prop_edit.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.data.prop_edit = None;
                    self.edit.active_input = ActiveInput::None;
                }
                "enter" => self.commit_prop_edit(),
                "backspace" => {
                    if let Some(edit) = &mut self.data.prop_edit {
                        if edit.editing_key {
                            edit.key.pop();
                        } else {
                            edit.buffer.pop();
                        }
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some(edit) = &mut self.data.prop_edit {
                                if edit.editing_key {
                                    edit.key.push_str(ch);
                                } else {
                                    edit.buffer.push_str(ch);
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        // Relation editor (search + multi-select)
        let relation_base = self
            .data
            .base_states
            .iter()
            .find(|(_, s)| s.relation_edit.is_some())
            .map(|(rel, _)| rel.clone());
        if let Some(base_rel) = relation_base {
            match ks.key.as_str() {
                "escape" | "enter" if ks.key == "escape" => {
                    if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        s.relation_edit = None;
                    }
                }
                "enter" => {
                    let index = self
                        .data
                        .base_states
                        .get(&base_rel)
                        .and_then(|s| s.relation_edit.as_ref().map(|e| e.index))
                        .unwrap_or(0);
                    let candidates = self.relation_candidate_paths(&base_rel);
                    if let Some(target) = candidates.get(index).cloned() {
                        self.toggle_relation_target(&base_rel, &target);
                    }
                }
                "up" | "down" => {
                    let count = self.relation_candidate_paths(&base_rel).len();
                    if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        if let Some(e) = &mut s.relation_edit {
                            if count > 0 {
                                e.index = if ks.key == "down" {
                                    (e.index + 1).min(count - 1)
                                } else {
                                    e.index.saturating_sub(1)
                                };
                            }
                        }
                    }
                }
                "backspace" => {
                    if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        if let Some(e) = &mut s.relation_edit {
                            e.query.pop();
                            e.index = 0;
                        }
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                                if let Some(e) = &mut s.relation_edit {
                                    e.query.push_str(ch);
                                    e.index = 0;
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        // Base cell edit / filter
        let focused_base = self
            .data
            .base_states
            .iter()
            .find(|(_, s)| s.editing.is_some() || s.filter_focused)
            .map(|(rel, _)| rel.clone());
        if let Some(base_rel) = focused_base {
            let editing = self
                .data
                .base_states
                .get(&base_rel)
                .map(|s| s.editing.is_some())
                .unwrap_or(false);
            match ks.key.as_str() {
                "escape" => {
                    if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        s.editing = None;
                        s.filter_focused = false;
                    }
                }
                "enter" => {
                    if editing {
                        self.commit_cell_edit(&base_rel);
                    } else if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        s.filter_focused = false;
                    }
                }
                "backspace" => {
                    if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                        if let Some(edit) = &mut s.editing {
                            edit.buffer.pop();
                        } else {
                            s.filter.pop();
                        }
                    }
                }
                _ => {
                    if !secondary {
                        if let Some(ch) = &ks.key_char {
                            if let Some(s) = self.data.base_states.get_mut(&base_rel) {
                                if let Some(edit) = &mut s.editing {
                                    edit.buffer.push_str(ch);
                                } else {
                                    s.filter.push_str(ch);
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn commit_prop_edit(&mut self) {
        let Some(edit) = self.data.prop_edit.take() else {
            return;
        };
        if edit.editing_key {
            let key = edit.key.trim().to_string();
            if key.is_empty() {
                return;
            }
            // Existing property: jump to editing its value.
            let existing = self
                .note_content(&edit.rel)
                .map(|c| properties::parse_properties(&c))
                .and_then(|p| {
                    p.properties
                        .into_iter()
                        .find(|prop| prop.key == key)
                        .map(|prop| prop.value.display())
                });
            self.data.prop_edit = Some(PropEdit {
                rel: edit.rel,
                key,
                buffer: existing.unwrap_or_default(),
                editing_key: false,
            });
            return;
        }
        let ty = {
            let inferred = self
                .note_content(&edit.rel)
                .map(|c| properties::parse_properties(&c))
                .and_then(|p| {
                    p.properties
                        .into_iter()
                        .find(|prop| prop.key == edit.key)
                        .map(|prop| prop.ty)
                })
                .unwrap_or_else(|| properties::infer_type(&edit.key, &edit.buffer));
            self.effective_prop_type(&edit.key, inferred)
        };
        match self.write_property(&edit.rel, &edit.key, ty, &edit.buffer) {
            Ok(()) => self.core.status_msg = format!("已更新属性 {}", edit.key),
            Err(e) => {
                self.core.status_msg = e;
                self.data.prop_edit = Some(edit);
            }
        }
    }

    pub(crate) fn commit_cell_edit(&mut self, base_rel: &str) {
        let edit = self
            .data
            .base_states
            .get_mut(base_rel)
            .and_then(|s| s.editing.take());
        let Some(edit) = edit else { return };
        let ty = {
            let inferred = self
                .core
                .index
                .note(&edit.rel)
                .and_then(|n| n.props.get(&edit.column))
                .map(|v| match v {
                    PropValue::Number(_) => PropType::Number,
                    PropValue::Bool(_) => PropType::Checkbox,
                    PropValue::Date(_) => PropType::Date,
                    PropValue::DateTime(_) => PropType::Datetime,
                    PropValue::List(_) => {
                        if edit.column == "tags" {
                            PropType::Tags
                        } else {
                            PropType::List
                        }
                    }
                    PropValue::Link(_) => PropType::Link,
                    _ => PropType::Text,
                })
                .unwrap_or_else(|| properties::infer_type(&edit.column, &edit.buffer));
            self.effective_prop_type(&edit.column, inferred)
        };
        match self.write_property(&edit.rel, &edit.column, ty, &edit.buffer) {
            Ok(()) => {}
            Err(e) => self.core.status_msg = e,
        }
    }
}
