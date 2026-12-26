//! 多维表附件字段编辑：点击附件单元格（或画廊详情抽屉的附件行）
//! 开编辑浮层——缩略图/文件行、删除单个、上下排序（首图=画廊
//! 封面）、添加（文件选择器多选 / 拖文件到单元格或浮层 /
//! Cmd+V 粘贴图片）。文件落 vault 附件目录（设置→文件与链接），
//! 单元格存相对表文件夹的 href（与 Note 字段、画廊封面同一约定，
//! `field::note_href`）；删除只移除引用，不删 vault 里的文件。
//! 表单视图的附件控件同路：草稿先暂存（外部路径 / 粘贴字节），
//! 提交时才落附件目录写单元格，失败回滚已存文件不留孤儿。
//! docs/qbase.md。

use gpui::{
    div, img, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, MouseDownEvent,
    SharedString,
};

use crate::icons::icon;
use crate::qbase::table::{field, query};
use crate::qbase::table_model::{Attachment, FieldType, RecId, Value, ViewId};
use crate::qbase_gallery_ui::gallery_cover_path;
use crate::qbase_ui::QBaseAttachEdit;
use crate::*;

/// One dropped/picked file's cap, same as drag-into-document.
pub(crate) const MAX_ATTACH_BYTES: u64 = 100 * 1024 * 1024;

/// Append new attachments, skipping paths already in the cell
/// (dropping the same file twice must not duplicate the row).
pub(crate) fn attach_add(
    mut files: Vec<Attachment>,
    new: Vec<Attachment>,
) -> (Vec<Attachment>, usize) {
    let mut added = 0;
    for a in new {
        if !files.iter().any(|f| f.path == a.path) {
            files.push(a);
            added += 1;
        }
    }
    (files, added)
}

/// Remove the attachment at `idx` (reference only — the vault file
/// stays). Out-of-range is a no-op.
pub(crate) fn attach_remove(mut files: Vec<Attachment>, idx: usize) -> Vec<Attachment> {
    if idx < files.len() {
        files.remove(idx);
    }
    files
}

/// Move the attachment at `idx` one step (`delta` -1/+1); the first
/// image in the list is the gallery cover, so order is user-visible.
pub(crate) fn attach_move(mut files: Vec<Attachment>, idx: usize, delta: i32) -> Vec<Attachment> {
    let target = idx as i32 + delta;
    if idx < files.len() && target >= 0 && (target as usize) < files.len() {
        files.swap(idx, target as usize);
    }
    files
}

/// Validate one candidate file before it lands in the vault.
/// Images additionally pass `image_ops::prepare_for_vault` at save
/// time (sniff/caps/transcode); here: non-empty, size cap, and no
/// script-bearing SVG masquerading by extension.
pub(crate) fn attach_validate(name: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err(format!("{name} 是空文件，未添加"));
    }
    if bytes.len() as u64 > MAX_ATTACH_BYTES {
        return Err(format!("{name} 过大（上限 100 MB），未添加"));
    }
    if name.to_lowercase().ends_with(".svg")
        && crate::image_ops::sniff(bytes) != Some(crate::image_ops::ImgKind::Svg)
    {
        return Err(format!("{name} 不是安全的 SVG（或含脚本），未添加"));
    }
    Ok(())
}

/// The cell value for a file list: empty list spells Empty.
pub(crate) fn attach_value(files: Vec<Attachment>) -> Value {
    if files.is_empty() {
        Value::Empty
    } else {
        Value::Files(files)
    }
}

/// One pending form attachment: nothing is written to the vault
/// until submit. Picked/dropped files stay as external paths
/// (re-read at submit); pasted images carry their bytes.
#[derive(Clone)]
pub enum FormAttachDraft {
    Path(std::path::PathBuf),
    Image { name: String, bytes: Vec<u8> },
}

impl FormAttachDraft {
    pub fn name(&self) -> String {
        match self {
            FormAttachDraft::Path(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "文件".into()),
            FormAttachDraft::Image { name, .. } => name.clone(),
        }
    }

    pub fn is_image(&self) -> bool {
        match self {
            FormAttachDraft::Path(p) => query::is_image_name(&p.to_string_lossy()),
            FormAttachDraft::Image { .. } => true,
        }
    }
}

/// Append form drafts, skipping external paths already picked
/// (same file chosen twice must not land twice at submit).
/// Pasted images always append — each paste is its own file.
pub(crate) fn form_attach_add(
    mut drafts: Vec<FormAttachDraft>,
    new: Vec<FormAttachDraft>,
) -> (Vec<FormAttachDraft>, usize) {
    let mut added = 0;
    for d in new {
        let dup = match &d {
            FormAttachDraft::Path(p) => drafts
                .iter()
                .any(|x| matches!(x, FormAttachDraft::Path(q) if q == p)),
            FormAttachDraft::Image { .. } => false,
        };
        if !dup {
            drafts.push(d);
            added += 1;
        }
    }
    (drafts, added)
}

/// Remove the draft at `idx`; nothing was stored yet, so removal
/// is the whole cleanup. Out-of-range is a no-op.
pub(crate) fn form_attach_remove(
    mut drafts: Vec<FormAttachDraft>,
    idx: usize,
) -> Vec<FormAttachDraft> {
    if idx < drafts.len() {
        drafts.remove(idx);
    }
    drafts
}

/// Cheap add-time check for a picked/dropped path (metadata only;
/// content validation — sniff/SVG/caps — runs again at submit
/// store time via `attach_validate`/`prepare_for_vault`).
pub(crate) fn form_attach_check_path(path: &std::path::Path) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "文件".into());
    match std::fs::metadata(path) {
        Ok(m) if !m.is_file() => Err(format!("{name} 不是文件，未添加")),
        Ok(m) if m.len() == 0 => Err(format!("{name} 是空文件，未添加")),
        Ok(m) if m.len() > MAX_ATTACH_BYTES => Err(format!("{name} 过大（上限 100 MB），未添加")),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("读取 {name} 失败：{e}")),
    }
}

impl AppView {
    pub(crate) fn qbase_open_attach(&mut self, rel: &str, rec: RecId, fid: u64, x: f32, y: f32) {
        self.qbase_commit_edit(rel);
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.attach_edit = Some(QBaseAttachEdit {
                rec,
                fid,
                anchor_x: x,
                anchor_y: y,
            });
        }
    }

    /// Current attachments of one cell (empty when missing/not Files).
    pub(crate) fn qbase_attach_files(&self, rel: &str, rec: RecId, fid: u64) -> Vec<Attachment> {
        self.data
            .qbase_states
            .get(rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| {
                doc.base.tables.iter().find_map(|tb| {
                    tb.records
                        .iter()
                        .find(|r| r.id == rec)
                        .map(|r| match r.get(fid) {
                            Value::Files(fs) => fs.clone(),
                            _ => Vec::new(),
                        })
                })
            })
            .unwrap_or_default()
    }

    /// Write the whole list back as one undo step and save.
    pub(crate) fn qbase_attach_set(
        &mut self,
        rel: &str,
        rec: RecId,
        fid: u64,
        files: Vec<Attachment>,
    ) {
        let Some(tid) = self.qbase_table_id(rel) else {
            return;
        };
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            if let Some(doc) = &mut s.doc {
                doc.set_cells(tid, vec![(rec, fid, attach_value(files))]);
            }
        }
        self.qbase_save(rel);
    }

    /// Save one external file into the attachment folder and return
    /// its cell entry (href relative to the table folder) plus the
    /// vault-relative path stored (form submit rolls it back if a
    /// later draft or the record save fails). Images keep their
    /// stem with the sniffed format's extension, exactly like
    /// drag-into-document.
    fn qbase_attach_store(
        &mut self,
        rel: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<(Attachment, String), String> {
        attach_validate(name, bytes)?;
        let vault_rel = if crate::image_ops::sniff(bytes).is_some() {
            let (stored, ext) = crate::image_ops::prepare_for_vault(bytes)?;
            let stem = name
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(name)
                .to_string();
            self.save_attachment(&format!("{stem}.{ext}"), &stored)?
        } else {
            self.save_attachment(name, bytes)?
        };
        let shown = vault_rel
            .rsplit('/')
            .next()
            .unwrap_or(&vault_rel)
            .to_string();
        Ok((
            Attachment {
                path: field::note_href(rel, &vault_rel),
                name: shown,
            },
            vault_rel,
        ))
    }

    /// Add external files (picker / drop) to a cell: each lands in
    /// the attachment folder, the list writes back once (one undo).
    pub(crate) fn qbase_attach_add_paths(
        &mut self,
        rel: &str,
        rec: RecId,
        fid: u64,
        paths: &[std::path::PathBuf],
    ) {
        let mut new = Vec::new();
        let mut rejected: Option<String> = None;
        for path in paths {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > MAX_ATTACH_BYTES {
                rejected = Some(format!("{name} 过大（上限 100 MB），未添加"));
                continue;
            }
            match std::fs::read(path) {
                Ok(bytes) => match self.qbase_attach_store(rel, &name, &bytes) {
                    Ok((a, _)) => new.push(a),
                    Err(e) => rejected = Some(e),
                },
                Err(e) => rejected = Some(format!("读取 {name} 失败：{e}")),
            }
        }
        self.qbase_attach_append(rel, rec, fid, new, rejected);
    }

    /// Add clipboard image bytes (Cmd+V while the editor is open).
    pub(crate) fn qbase_attach_add_image(&mut self, rel: &str, rec: RecId, fid: u64, bytes: &[u8]) {
        match self.save_pasted_image(bytes) {
            Ok(vault_rel) => {
                let shown = vault_rel
                    .rsplit('/')
                    .next()
                    .unwrap_or(&vault_rel)
                    .to_string();
                let a = Attachment {
                    path: field::note_href(rel, &vault_rel),
                    name: shown,
                };
                self.qbase_attach_append(rel, rec, fid, vec![a], None);
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    fn qbase_attach_append(
        &mut self,
        rel: &str,
        rec: RecId,
        fid: u64,
        new: Vec<Attachment>,
        rejected: Option<String>,
    ) {
        if new.is_empty() {
            if let Some(e) = rejected {
                self.core.status_msg = e;
            }
            return;
        }
        let cur = self.qbase_attach_files(rel, rec, fid);
        let (files, added) = attach_add(cur, new);
        if added > 0 {
            self.qbase_attach_set(rel, rec, fid, files);
            self.core.status_msg = format!("已添加 {added} 个附件");
        } else {
            self.core.status_msg = "附件已在单元格中，未重复添加".into();
        }
        if let Some(e) = rejected {
            self.core.status_msg = format!("{}；{e}", self.core.status_msg);
        }
    }

    /// Native multi-file picker for the open attachment editor.
    pub(crate) fn qbase_attach_pick(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Some(edit) = self
            .data
            .qbase_states
            .get(rel)
            .and_then(|s| s.attach_edit.clone())
        else {
            return;
        };
        let rel_owned = rel.to_string();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择附件文件".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.qbase_attach_add_paths(&rel_owned, edit.rec, edit.fid, &paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Add picked/dropped paths as form drafts (nothing stored
    /// until submit). Rejections surface in the status bar.
    pub(crate) fn qbase_form_attach_add_paths(
        &mut self,
        rel: &str,
        vid: ViewId,
        fid: u64,
        paths: &[std::path::PathBuf],
    ) {
        let mut new = Vec::new();
        let mut rejected: Option<String> = None;
        for path in paths {
            match form_attach_check_path(path) {
                Ok(()) => new.push(FormAttachDraft::Path(path.clone())),
                Err(e) => rejected = Some(e),
            }
        }
        if let Some(s) = self.data.qbase_states.get_mut(rel) {
            s.form_attach_focus = Some((vid, fid));
            s.form_done = None;
            if !new.is_empty() {
                let cur = s.form_attach.remove(&(vid, fid)).unwrap_or_default();
                let (drafts, added) = form_attach_add(cur, new);
                s.form_attach.insert((vid, fid), drafts);
                self.core.status_msg = if added > 0 {
                    format!("已选 {added} 个附件，提交时存入附件目录")
                } else {
                    "附件已选，未重复添加".into()
                };
            }
        }
        if let Some(e) = rejected {
            self.core.status_msg = e;
        }
    }

    /// Add clipboard image bytes as a form draft (validated now so
    /// a bad paste fails here, not at submit).
    pub(crate) fn qbase_form_attach_add_image(
        &mut self,
        rel: &str,
        vid: ViewId,
        fid: u64,
        bytes: &[u8],
    ) {
        match crate::image_ops::prepare_for_vault(bytes) {
            Ok((_, ext)) => {
                let draft = FormAttachDraft::Image {
                    name: format!("粘贴的图片.{ext}"),
                    bytes: bytes.to_vec(),
                };
                if let Some(s) = self.data.qbase_states.get_mut(rel) {
                    s.form_attach_focus = Some((vid, fid));
                    s.form_done = None;
                    let cur = s.form_attach.remove(&(vid, fid)).unwrap_or_default();
                    let (drafts, _) = form_attach_add(cur, vec![draft]);
                    s.form_attach.insert((vid, fid), drafts);
                }
                self.core.status_msg = "已粘贴图片，提交时存入附件目录".into();
            }
            Err(e) => self.core.status_msg = e,
        }
    }

    /// Native multi-file picker for a form attachment control.
    pub(crate) fn qbase_form_attach_pick(
        &mut self,
        rel: &str,
        vid: ViewId,
        fid: u64,
        cx: &mut Context<Self>,
    ) {
        let rel_owned = rel.to_string();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择附件文件".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.qbase_form_attach_add_paths(&rel_owned, vid, fid, &paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Submit-time store: every draft lands in the attachment
    /// folder and becomes a cell entry (href relative to the table
    /// folder, same convention as the cell editor). On any failure
    /// the files stored so far are deleted again — a failed submit
    /// leaves no orphans and the drafts stay for fixing/removing.
    /// On success also returns the stored vault paths so the caller
    /// can roll back if the record save itself fails.
    pub(crate) fn qbase_form_attach_store(
        &mut self,
        rel: &str,
        drafts: &[FormAttachDraft],
    ) -> Result<(Vec<Attachment>, Vec<String>), String> {
        let mut files = Vec::new();
        let mut stored: Vec<String> = Vec::new();
        for draft in drafts {
            let result = match draft {
                FormAttachDraft::Path(path) => {
                    let name = draft.name();
                    form_attach_check_path(path).and_then(|()| {
                        std::fs::read(path)
                            .map_err(|e| format!("读取 {name} 失败：{e}"))
                            .and_then(|bytes| self.qbase_attach_store(rel, &name, &bytes))
                    })
                }
                FormAttachDraft::Image { bytes, .. } => {
                    self.save_pasted_image(bytes).map(|vault_rel| {
                        let shown = vault_rel
                            .rsplit('/')
                            .next()
                            .unwrap_or(&vault_rel)
                            .to_string();
                        (
                            Attachment {
                                path: field::note_href(rel, &vault_rel),
                                name: shown,
                            },
                            vault_rel,
                        )
                    })
                }
            };
            match result {
                Ok((a, vault_rel)) => {
                    files.push(a);
                    stored.push(vault_rel);
                }
                Err(e) => {
                    self.qbase_form_attach_rollback(&stored);
                    return Err(e);
                }
            }
        }
        Ok((files, stored))
    }

    /// Delete files a failed submit stored (and drop them from the
    /// index). Only ever called with paths this submit created —
    /// unique naming means they cannot be pre-existing files.
    pub(crate) fn qbase_form_attach_rollback(&mut self, stored: &[String]) {
        for vault_rel in stored {
            let _ = std::fs::remove_file(self.core.index.root.join(vault_rel));
            self.core.index.remove_other_file(vault_rel);
        }
    }

    /// Form attachment control: drop zone + picked list (thumbnail /
    /// file row, remove per item) + add button. Clicking focuses
    /// the control so Cmd+V pastes an image into it.
    /// No `self`: called from form render while the file state is
    /// borrowed; interactions go through `cx.listener` as usual.
    pub(crate) fn qbase_form_attach_control(
        t: Theme,
        rel: &str,
        vid: ViewId,
        fid: u64,
        drafts: Vec<FormAttachDraft>,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rel_click = rel.to_string();
        let rel_drop = rel.to_string();
        let rel_pick = rel.to_string();
        let mut zone = div()
            .id(SharedString::from(format!("qbase-form-attach-{rel}-{fid}")))
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(10.))
            .py(px(9.))
            .rounded(px(7.))
            .border_1()
            .border_color(c(if focused { t.accent } else { t.border }))
            .bg(c(t.bg_secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.qbase_form_blur(&rel_click);
                if let Some(s) = this.data.qbase_states.get_mut(&rel_click) {
                    s.form_attach_focus = Some((vid, fid));
                    s.form_done = None;
                }
                cx.notify();
            }))
            .on_drop(
                cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                    let paths: Vec<std::path::PathBuf> = paths.paths().to_vec();
                    this.qbase_form_attach_add_paths(&rel_drop, vid, fid, &paths);
                    cx.notify();
                }),
            );
        if drafts.is_empty() {
            zone = zone.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child(icon("upload", 14., c(t.text_faint)))
                    .child("拖文件到此处、点「添加文件」多选，或点击后 Cmd+V 粘贴图片"),
            );
        }
        for (i, d) in drafts.iter().enumerate() {
            let rel_del = rel.to_string();
            let thumb = match d {
                FormAttachDraft::Path(p) if d.is_image() => div()
                    .flex_none()
                    .size(px(36.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .child(
                        img(p.clone())
                            .size(px(36.))
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element(),
                _ => div()
                    .flex_none()
                    .size(px(36.))
                    .rounded(px(6.))
                    .bg(c(t.bg_active))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        if d.is_image() { "image" } else { "paperclip" },
                        15.,
                        c(t.text_muted),
                    ))
                    .into_any_element(),
            };
            zone = zone.child(
                div()
                    .id(SharedString::from(format!(
                        "qbase-form-attach-{rel}-{fid}-{i}"
                    )))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .bg(c(t.bg_primary))
                    .child(thumb)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(c(t.text))
                                    .child(d.name()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(t.text_faint))
                                    .child("提交时存入附件目录"),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "qbase-form-attach-del-{rel}-{fid}-{i}"
                            )))
                            .flex_none()
                            .px(px(4.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .hover(|s| s.bg(c(t.bg_hover)))
                            .child(icon("x", 13., c(t.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(s) = this.data.qbase_states.get_mut(&rel_del) {
                                    let cur = s.form_attach.remove(&(vid, fid)).unwrap_or_default();
                                    let drafts = form_attach_remove(cur, i);
                                    if drafts.is_empty() {
                                        s.form_attach.remove(&(vid, fid));
                                    } else {
                                        s.form_attach.insert((vid, fid), drafts);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        zone.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "qbase-form-attach-add-{rel}-{fid}"
                        )))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(c(t.accent))
                        .text_size(px(12.5))
                        .text_color(c(0xffffff))
                        .hover(|s| s.opacity(0.9))
                        .child(icon("upload", 13., c(0xffffff)))
                        .child("添加文件")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.qbase_form_blur(&rel_pick);
                            if let Some(s) = this.data.qbase_states.get_mut(&rel_pick) {
                                s.form_attach_focus = Some((vid, fid));
                            }
                            this.qbase_form_attach_pick(&rel_pick, vid, fid, cx);
                            cx.notify();
                        })),
                )
                .when(!drafts.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(t.text_faint))
                            .child(format!("已选 {} 个附件", drafts.len())),
                    )
                }),
        )
        .into_any_element()
    }

    /// Screenshot staging: form view with two attachment drafts
    /// picked (cover image + svg from the sample vault) and the
    /// primary field filled.
    pub fn qbase_demo_form_attach(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        let root = self.core.index.root.clone();
        let Some(s) = self.data.qbase_states.get_mut(rel) else {
            return;
        };
        let ids = s.doc.as_ref().and_then(|d| {
            let table = d.base.tables.first()?;
            let form = table
                .views
                .iter()
                .find(|v| v.kind == crate::qbase::table_model::ViewKind::Form)?;
            let cover = table
                .fields
                .iter()
                .find(|f| f.ty == FieldType::Attachment)?;
            Some((table.id, form.id, cover.id, table.fields[0].id))
        });
        let Some((tid, vid, fid, primary)) = ids else {
            return;
        };
        // Stage the attachment field second so the control is in
        // frame (in-memory only, never saved).
        if let Some(doc) = &mut s.doc {
            doc.edit_view(tid, vid, |v| {
                if !v.opts.form.iter().any(|c| c.field == fid) {
                    v.opts.form.push(crate::qbase::table_model::FormField {
                        field: fid,
                        required: false,
                        help: String::new(),
                    });
                }
                if let Some(pos) = v.opts.form.iter().position(|c| c.field == fid) {
                    let cf = v.opts.form.remove(pos);
                    v.opts.form.insert(1.min(v.opts.form.len()), cf);
                }
            });
            doc.dirty = Default::default();
        }
        s.view_sel.insert(tid, vid);
        s.form_text.insert((vid, primary), "新项目登记".into());
        s.form_attach.insert(
            (vid, fid),
            vec![
                FormAttachDraft::Path(root.join("附件/画廊封面/cover-1.png")),
                FormAttachDraft::Path(root.join("附件/架构图.svg")),
                FormAttachDraft::Image {
                    name: "粘贴的图片.png".into(),
                    bytes: Vec::new(),
                },
            ],
        );
        s.form_attach_focus = Some((vid, fid));
    }

    /// Screenshot staging: attachment editor open on the first
    /// record's 封面 cell.
    pub fn qbase_demo_attach(&mut self, rel: &str) {
        self.qbase_ensure(rel);
        let target = self.data.qbase_states.get(rel).and_then(|s| {
            s.doc.as_ref().and_then(|doc| {
                doc.base.tables.first().and_then(|tb| {
                    let fid = tb.fields.iter().find(|f| f.ty == FieldType::Attachment)?.id;
                    let rec = tb.records.first()?.id;
                    Some((rec, fid))
                })
            })
        });
        if let Some((rec, fid)) = target {
            self.qbase_open_attach(rel, rec, fid, 900., 200.);
        }
    }

    pub fn render_qbase_attach_editor(
        &mut self,
        win_w: f32,
        win_h: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((rel, edit)) = self
            .data
            .qbase_states
            .iter()
            .find_map(|(rel, s)| s.attach_edit.clone().map(|e| (rel.clone(), e)))
        else {
            return Vec::new();
        };
        let t = self.theme();
        let files = self.qbase_attach_files(&rel, edit.rec, edit.fid);
        let field_name = self
            .data
            .qbase_states
            .get(&rel)
            .and_then(|s| s.doc.as_ref())
            .and_then(|doc| {
                doc.base
                    .tables
                    .iter()
                    .find_map(|tb| tb.field(edit.fid).map(|f| f.name.clone()))
            })
            .unwrap_or_else(|| "附件".to_string());
        // First image = gallery cover; badge it so sorting reads.
        let cover_idx = files
            .iter()
            .position(|a| query::is_image_name(&a.name) || query::is_image_name(&a.path));
        let root_dir = self.core.index.root.clone();
        let (x, y) =
            crate::menu::place_menu(edit.anchor_x, edit.anchor_y + 8., 340., 420., win_w, win_h);
        let rel_close = rel.clone();
        let rel_drop = rel.clone();
        let rel_pick = rel.clone();
        let (rec, fid) = (edit.rec, edit.fid);

        let mut list = div()
            .id("qbase-attach-list")
            .flex()
            .flex_col()
            .max_h(px(300.))
            .overflow_y_scroll()
            .p(px(6.))
            .gap(px(2.));
        if files.is_empty() {
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(16.))
                    .text_size(px(12.5))
                    .text_color(c(t.text_faint))
                    .child("暂无附件。添加文件、拖文件到此处，或 Cmd+V 粘贴图片。"),
            );
        }
        for (i, a) in files.iter().enumerate() {
            let thumb_path = if query::is_image_name(&a.name) || query::is_image_name(&a.path) {
                gallery_cover_path(&root_dir, &rel, &a.path)
            } else {
                None
            };
            let rel_up = rel.clone();
            let rel_down = rel.clone();
            let rel_del = rel.clone();
            let rel_open = rel.clone();
            let path_open = a.path.clone();
            let btn = |id: String, name: &'static str, enabled: bool| {
                div()
                    .id(SharedString::from(id))
                    .flex_none()
                    .px(px(4.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .when(enabled, |d| d.hover(|s| s.bg(c(t.bg_hover))))
                    .child(icon(
                        name,
                        13.,
                        c(if enabled { t.text_muted } else { t.text_faint }),
                    ))
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!(
                        "qbase-attach-{rel}-{rec}-{fid}-{i}"
                    )))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .hover(|s| s.bg(c(t.bg_hover)))
                    .child(match thumb_path {
                        Some(p) => div()
                            .flex_none()
                            .size(px(40.))
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(img(p).size(px(40.)).object_fit(gpui::ObjectFit::Cover))
                            .into_any_element(),
                        None => div()
                            .flex_none()
                            .size(px(40.))
                            .rounded(px(6.))
                            .bg(c(t.bg_active))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("paperclip", 16., c(t.text_muted)))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(c(t.text))
                                            .child(a.name.clone()),
                                    )
                                    .when(cover_idx == Some(i), |d| {
                                        d.child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(rgb(t.accent).opacity(0.16))
                                                .text_size(px(10.5))
                                                .text_color(c(t.accent))
                                                .child("封面"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c(t.text_faint))
                                    .child(a.path.clone()),
                            ),
                    )
                    .child(
                        btn(format!("qbase-attach-up-{rel}-{i}"), "chevron-up", i > 0).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let files =
                                    attach_move(this.qbase_attach_files(&rel_up, rec, fid), i, -1);
                                this.qbase_attach_set(&rel_up, rec, fid, files);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        btn(
                            format!("qbase-attach-down-{rel}-{i}"),
                            "chevron-down",
                            i + 1 < files.len(),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let files =
                                attach_move(this.qbase_attach_files(&rel_down, rec, fid), i, 1);
                            this.qbase_attach_set(&rel_down, rec, fid, files);
                            cx.notify();
                        })),
                    )
                    .child(
                        btn(format!("qbase-attach-del-{rel}-{i}"), "x", true).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let files =
                                    attach_remove(this.qbase_attach_files(&rel_del, rec, fid), i);
                                this.qbase_attach_set(&rel_del, rec, fid, files);
                                this.core.status_msg =
                                    "已移除附件引用（文件保留在附件目录）".into();
                                cx.notify();
                            }),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Open the file in the vault when it resolves.
                        if let Some(vault_rel) = field::note_rel(&rel_open, &path_open) {
                            if this.core.index.root.join(&vault_rel).is_file() {
                                this.open_note(&vault_rel);
                            }
                        }
                        cx.notify();
                    })),
            );
        }

        vec![
            overlay_scrim("qbase-attach-scrim")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(s) = this.data.qbase_states.get_mut(&rel_close) {
                            s.attach_edit = None;
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            overlay_panel(cx)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(340.))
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
                        .child(icon("paperclip", 13., c(t.text_faint)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(t.text))
                                .child(field_name),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c(t.text_faint))
                                .child(format!("{} 个附件", files.len())),
                        ),
                )
                .child(list)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(c(t.border))
                        .child(
                            div()
                                .id("qbase-attach-add")
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .px(px(9.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .bg(c(t.accent))
                                .text_size(px(12.5))
                                .text_color(c(0xffffff))
                                .hover(|s| s.opacity(0.9))
                                .child(icon("upload", 13., c(0xffffff)))
                                .child("添加文件")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.qbase_attach_pick(&rel_pick, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(11.5))
                                .text_color(c(t.text_faint))
                                .child("拖文件到此处或 Cmd+V 粘贴图片；删除只移除引用"),
                        ),
                )
                .on_drop(
                    cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                        let paths: Vec<std::path::PathBuf> = paths.paths().to_vec();
                        this.qbase_attach_add_paths(&rel_drop, rec, fid, &paths);
                        cx.notify();
                    }),
                )
                .into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(path: &str) -> Attachment {
        Attachment {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
        }
    }

    #[test]
    fn attach_add_remove_move_roundtrip() {
        let (files, added) = attach_add(vec![att("../附件/a.png")], vec![att("../附件/b.pdf")]);
        assert_eq!(added, 1);
        assert_eq!(files.len(), 2);
        // Duplicate path is skipped, not duplicated.
        let (files, added) = attach_add(files, vec![att("../附件/a.png")]);
        assert_eq!(added, 0);
        assert_eq!(files.len(), 2);
        // Move second to front (becomes cover if image), bounds clamp.
        let files = attach_move(files, 1, -1);
        assert_eq!(files[0].path, "../附件/b.pdf");
        let files = attach_move(files, 0, -1);
        assert_eq!(files[0].path, "../附件/b.pdf");
        let files = attach_move(files, 9, 1);
        assert_eq!(files.len(), 2);
        // Remove one, then all -> Empty value.
        let files = attach_remove(files, 0);
        assert_eq!(files.len(), 1);
        let files = attach_remove(files, 5);
        assert_eq!(files.len(), 1);
        assert_eq!(attach_value(attach_remove(files, 0)), Value::Empty);
        assert!(matches!(
            attach_value(vec![att("x.png")]),
            Value::Files(fs) if fs.len() == 1
        ));
    }

    #[test]
    fn attach_href_is_relative_to_table_folder() {
        // Same convention as Note cells / gallery covers.
        assert_eq!(
            field::note_href("项目/项目管理.sqlite", "附件/图.png"),
            "../附件/图.png"
        );
        assert_eq!(field::note_href("表.sqlite", "附件/图.png"), "附件/图.png");
        assert_eq!(
            field::note_href("项目/子/表.sqlite", "项目/附件/图.png"),
            "../附件/图.png"
        );
        // And resolves back to the vault path.
        assert_eq!(
            field::note_rel("项目/项目管理.sqlite", "../附件/图.png").as_deref(),
            Some("附件/图.png")
        );
    }

    #[test]
    fn form_attach_drafts_add_remove_dedupe() {
        let p = |s: &str| FormAttachDraft::Path(s.into());
        let img = |name: &str| FormAttachDraft::Image {
            name: name.into(),
            bytes: vec![1, 2, 3],
        };
        let (drafts, added) = form_attach_add(vec![], vec![p("/tmp/a.png"), p("/tmp/b.pdf")]);
        assert_eq!(added, 2);
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].name(), "a.png");
        assert!(drafts[0].is_image());
        assert!(!drafts[1].is_image());
        // Same path picked again is skipped; pasted images always add.
        let (drafts, added) = form_attach_add(
            drafts,
            vec![
                p("/tmp/a.png"),
                img("粘贴的图片.png"),
                img("粘贴的图片.png"),
            ],
        );
        assert_eq!(added, 2);
        assert_eq!(drafts.len(), 4);
        assert!(drafts[2].is_image());
        // Remove one / out-of-range no-op / remove all.
        let drafts = form_attach_remove(drafts, 1);
        assert_eq!(drafts.len(), 3);
        assert_eq!(drafts[1].name(), "粘贴的图片.png");
        let drafts = form_attach_remove(drafts, 9);
        assert_eq!(drafts.len(), 3);
        let drafts = form_attach_remove(form_attach_remove(form_attach_remove(drafts, 0), 0), 0);
        assert!(drafts.is_empty());
    }

    #[test]
    fn form_attach_check_path_validates_metadata() {
        let dir = std::env::temp_dir().join(format!("obnote-form-attach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("图.png");
        std::fs::write(&ok, b"png-bytes").unwrap();
        assert!(form_attach_check_path(&ok).is_ok());
        let empty = dir.join("空.pdf");
        std::fs::write(&empty, b"").unwrap();
        assert!(form_attach_check_path(&empty).is_err());
        assert!(form_attach_check_path(&dir).is_err(), "directory rejected");
        assert!(form_attach_check_path(&dir.join("不存在.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_validate_rejects_empty_and_script_svg() {
        assert!(attach_validate("a.pdf", b"%PDF-1.4").is_ok());
        assert!(attach_validate("a.pdf", b"").is_err());
        assert!(attach_validate("a.svg", b"<svg xmlns='x'></svg>").is_ok());
        assert!(attach_validate("a.svg", b"<svg><script>alert(1)</script></svg>").is_err());
        assert!(attach_validate("a.svg", b"not svg at all").is_err());
        // Non-image files of any other kind are accepted as-is.
        assert!(attach_validate("数据.xlsx", b"PK\x03\x04").is_ok());
    }
}
