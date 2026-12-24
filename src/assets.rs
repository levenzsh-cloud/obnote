//! P2 数据层：附件/资产管理（纯逻辑，纯 std）。
//!
//! 提供附件分类、笔记内附件引用提取、引用统计、重命名时引用改写，
//! 以及粘贴图片落盘文件名生成。所有路径均为 vault 相对路径（`/` 分隔）。

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Image,
    Pdf,
    Audio,
    Video,
    Other,
}

impl AssetKind {
    pub fn label_cn(&self) -> &'static str {
        match self {
            AssetKind::Image => "图片",
            AssetKind::Pdf => "PDF",
            AssetKind::Audio => "音频",
            AssetKind::Video => "视频",
            AssetKind::Other => "其他",
        }
    }

    /// 按扩展名分类（大小写不敏感）。
    pub fn from_path(rel_path: &str) -> AssetKind {
        match extension_of(rel_path).to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" => AssetKind::Image,
            "pdf" => AssetKind::Pdf,
            "mp3" | "wav" | "ogg" | "m4a" | "flac" => AssetKind::Audio,
            "mp4" | "mov" | "webm" | "mkv" => AssetKind::Video,
            _ => AssetKind::Other,
        }
    }

    /// 是否为附件：非 `.md`/`.base`/`.canvas`，且路径中无隐藏段（`.` 开头）。
    pub fn is_attachment(rel_path: &str) -> bool {
        if rel_path.is_empty() || rel_path.ends_with('/') {
            return false;
        }
        for segment in rel_path.split('/') {
            if segment.is_empty() {
                continue;
            }
            if segment.starts_with('.') {
                return false;
            }
        }
        !matches!(
            extension_of(rel_path).to_ascii_lowercase().as_str(),
            "md" | "base" | "canvas"
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub rel_path: String,
    pub name: String,
    pub kind: AssetKind,
    pub size: u64,
    pub mtime: Option<i64>,
}

impl Attachment {
    /// 由相对路径派生文件名与分类的便捷构造。
    #[allow(dead_code)] // pub API surface
    pub fn new(rel_path: String, size: u64, mtime: Option<i64>) -> Attachment {
        let name = file_name(&rel_path).to_string();
        let kind = AssetKind::from_path(&rel_path);
        Attachment {
            rel_path,
            name,
            kind,
            size,
            mtime,
        }
    }
}

/// 人类可读大小：B/KB/MB/GB（1024 进制），数值 <10 时显示一位小数。
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{} B", bytes);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // 进位后四舍五入可能顶到 1024（如 1023.96 KB），再进一位。
    if value >= 1023.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        let text = format!("{:.1}", value);
        if text == "10.0" {
            format!("10 {}", UNITS[unit])
        } else {
            format!("{} {}", text, UNITS[unit])
        }
    } else {
        format!("{:.0} {}", value, UNITS[unit])
    }
}

/// 粘贴图片落盘文件名：`attachments/粘贴图片-YYYYMMDD-HHMMSS.<ext>`（UTC+8）。
/// `ext` 可带或不带前导点；为空或含非法字符时回退 `png`。
pub fn pasted_image_name(unix_secs: i64, ext: &str) -> String {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let ext = if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        ext
    } else {
        "png".to_string()
    };
    let local = unix_secs + 8 * 3600;
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    format!(
        "attachments/粘贴图片-{:04}{:02}{:02}-{:02}{:02}{:02}.{}",
        year, month, day, hour, minute, second, ext
    )
}

/// 天数（自 1970-01-01）→ 公历年月日（Howard Hinnant 的 civil_from_days 算法）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------------------
// 路径辅助
// ---------------------------------------------------------------------------

/// 文件名（含扩展名）：最后一个 `/` 之后的部分。
pub fn file_name(rel_path: &str) -> &str {
    match rel_path.rfind('/') {
        Some(idx) => &rel_path[idx + 1..],
        None => rel_path,
    }
}

/// 所在文件夹：最后一个 `/` 之前的部分，根目录为 `""`。
pub fn parent_dir(rel_path: &str) -> &str {
    match rel_path.rfind('/') {
        Some(idx) => &rel_path[..idx],
        None => "",
    }
}

/// 扩展名（不含点）；无扩展名或以点开头的隐藏文件名返回 `""`。
fn extension_of(rel_path: &str) -> &str {
    let name = file_name(rel_path);
    match name.rfind('.') {
        Some(0) | None => "",
        Some(idx) => &name[idx + 1..],
    }
}

/// 词法规范化：去掉空段与 `.`，解析 `..`（越过根目录的 `..` 保留，
/// 这样它不会误匹配任何 vault 内路径）。
fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(&last) if last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// 百分号解码（`%20` → 空格等）；`+` 在路径中不作空格处理。
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = &text[i + 1..i + 3];
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 引用目标的规范形：百分号解码 + 词法规范化（去掉 `./`、前导 `/`）。
fn normalized_target(raw_target: &str) -> String {
    normalize_path(&percent_decode(raw_target.trim()))
}

fn is_external(target: &str) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("//")
}

/// 引用目标是否为附件：有扩展名、非 `.md`/`.base`/`.canvas`、非外链。
fn is_attachment_target(raw_target: &str) -> bool {
    let target = raw_target.trim();
    if target.is_empty() || is_external(target) {
        return false;
    }
    let decoded = percent_decode(target);
    let ext = extension_of(&decoded);
    !ext.is_empty() && !matches!(ext.to_ascii_lowercase().as_str(), "md" | "base" | "canvas")
}

// ---------------------------------------------------------------------------
// 引用解析（提取 / 统计 / 改写共用）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum RefStyle {
    Wiki {
        /// `#page=2` 之类的片段（不含 `#`），改写时原样保留。
        fragment: Option<String>,
        /// `|300` 之类的后缀（不含 `|`），改写时原样保留。
        suffix: Option<String>,
    },
    Md {
        alt: String,
        /// 原始 title（含引号），改写时原样保留。
        title: Option<String>,
        /// 原写法是否用了 `<...>` 包裹目标。
        angle: bool,
        /// 原目标是否百分号编码（如 `%20`）。
        encoded: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct RefSpan {
    start: usize,
    end: usize,
    /// 目标原始写法（去尺寸/片段/标题，未解码）。
    target: String,
    style: RefStyle,
}

/// 解析内容中全部附件引用（`![[...]]` 与 `![...](...)`），按出现顺序。
fn parse_refs(content: &str) -> Vec<RefSpan> {
    let bytes = content.as_bytes();
    let mut refs = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'!' && bytes[i + 1] == b'[' {
            if i + 2 < bytes.len() && bytes[i + 2] == b'[' {
                if let Some((span, next)) = parse_wiki_ref(content, i) {
                    refs.push(span);
                    i = next;
                    continue;
                }
            } else if let Some((span, next)) = parse_md_ref(content, i) {
                refs.push(span);
                i = next;
                continue;
            }
        }
        i += 1;
    }
    refs
}

fn parse_wiki_ref(content: &str, start: usize) -> Option<(RefSpan, usize)> {
    let inner_start = start + 3;
    let close = content[inner_start..].find("]]")? + inner_start;
    let inner = &content[inner_start..close];
    if inner.contains('\n') {
        return None;
    }
    let (main, suffix) = match inner.split_once('|') {
        Some((main, suffix)) => (main, Some(suffix.to_string())),
        None => (inner, None),
    };
    let (target, fragment) = match main.split_once('#') {
        Some((target, fragment)) => (target, Some(fragment.to_string())),
        None => (main, None),
    };
    let target = target.trim();
    if !is_attachment_target(target) {
        // 不是附件嵌入（如 ![[笔记]]、![[另一篇.md]]）。
        return None;
    }
    Some((
        RefSpan {
            start,
            end: close + 2,
            target: target.to_string(),
            style: RefStyle::Wiki { fragment, suffix },
        },
        close + 2,
    ))
}

fn parse_md_ref(content: &str, start: usize) -> Option<(RefSpan, usize)> {
    let alt_start = start + 2;
    let close = content[alt_start..].find("](")? + alt_start;
    let alt = &content[alt_start..close];
    if alt.contains('\n') {
        return None;
    }
    let bytes = content.as_bytes();
    let mut p = close + 2;
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') {
        p += 1;
    }
    if p >= bytes.len() {
        return None;
    }
    let (dest_raw, angle, mut p) = if bytes[p] == b'<' {
        let dest_start = p + 1;
        let dest_end = content[dest_start..].find('>')? + dest_start;
        if content[dest_start..dest_end].contains('\n') {
            return None;
        }
        (
            content[dest_start..dest_end].to_string(),
            true,
            dest_end + 1,
        )
    } else {
        // 无尖括号：目标到空白或未配对的 `)` 为止，文件名内的配对括号保留。
        let dest_start = p;
        let mut depth = 0i32;
        while p < bytes.len() {
            match bytes[p] {
                b'\\' if p + 1 < bytes.len() => p += 2,
                b'(' => {
                    depth += 1;
                    p += 1;
                }
                b')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    p += 1;
                }
                b' ' | b'\t' | b'\n' | b'\r' => break,
                _ => p += 1,
            }
        }
        (content[dest_start..p].to_string(), false, p)
    };
    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t') {
        p += 1;
    }
    // 可选 title：到配对 `)` 为止（引号内的 `)` 不算结束）。
    let title = if p < bytes.len() && bytes[p] != b')' {
        let title_start = p;
        let mut quote: Option<u8> = None;
        while p < bytes.len() {
            match (quote, bytes[p]) {
                (Some(q), b) if b == q => quote = None,
                (None, b'"') | (None, b'\'') => quote = Some(bytes[p]),
                (None, b')') => break,
                (None, b'\n') => return None,
                _ => {}
            }
            p += 1;
        }
        let raw = content[title_start..p].trim();
        if raw.is_empty() {
            None
        } else {
            Some(raw.to_string())
        }
    } else {
        None
    };
    if p >= bytes.len() || bytes[p] != b')' {
        return None;
    }
    let end = p + 1;
    let target = dest_raw.trim().to_string();
    if !is_attachment_target(&target) {
        return None;
    }
    let encoded = target.contains('%');
    Some((
        RefSpan {
            start,
            end,
            target,
            style: RefStyle::Md {
                alt: alt.to_string(),
                title,
                angle,
                encoded,
            },
        },
        end,
    ))
}

/// 从笔记内容提取附件引用目标（原始写法，去尺寸/片段/标题）。
///
/// 识别 `![[img.png]]`、`![[img.png|300]]`、`![](path)`、
/// `![](<path with space>)`、`![alt](path "title")`。
/// 不含 http(s)/data 外链，也不含 `![[笔记]]` 这类无扩展名或
/// `.md`/`.base`/`.canvas` 嵌入。按出现顺序返回，重复引用保留。
#[allow(dead_code)] // pub API surface
pub fn extract_asset_refs(content: &str) -> Vec<String> {
    parse_refs(content)
        .into_iter()
        .map(|span| span.target)
        .collect()
}

/// 引用统计：返回 附件 rel → 引用它的笔记 rel 列表（去重保序）。
///
/// 每个附件都出现在结果中（无引用时为空列表，便于找孤儿附件）。
/// 匹配规则：引用目标与附件 rel 精确相等；或目标无目录时按文件名匹配
/// （Obsidian 最短路径，同名附件都会被记为被引用，偏保守、避免误删）；
/// 或目标相对笔记所在文件夹解析后相等。目标的 `./`、前导 `/` 与
/// 百分号编码会被规范化后再比较。
pub fn reference_map(
    notes: &[(String, String)],
    attachments: &[String],
) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = attachments
        .iter()
        .map(|rel| (rel.clone(), Vec::new()))
        .collect();
    for (note_rel, content) in notes {
        let note_dir = parent_dir(note_rel);
        for span in parse_refs(content) {
            let target = normalized_target(&span.target);
            let has_dir = target.contains('/');
            let relative = if note_dir.is_empty() {
                target.clone()
            } else {
                normalize_path(&format!("{}/{}", note_dir, target))
            };
            for attachment in attachments {
                let matched = target == *attachment
                    || relative == *attachment
                    || (!has_dir && file_name(&target) == file_name(attachment));
                if matched {
                    let list = map.entry(attachment.clone()).or_default();
                    if !list.contains(note_rel) {
                        list.push(note_rel.clone());
                    }
                }
            }
        }
    }
    map
}

/// 重命名附件时改写一篇笔记内容中的引用。
///
/// 保持原写法风格：wikilink 仍 wikilink（保留 `|尺寸` 与 `#片段`），
/// Markdown 链接仍 Markdown 链接（保留 alt 与 title、尖括号/百分号编码风格）。
/// 新目标写法：原引用带目录则用新 rel_path，只有文件名则用新文件名；
/// 原引用带前导 `/` 时保留。无匹配引用时原样返回。
pub fn rewrite_asset_refs(content: &str, old_rel: &str, new_rel: &str) -> String {
    let old_norm = normalize_path(old_rel);
    let refs = parse_refs(content);
    if refs.is_empty() {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0;
    for span in &refs {
        let target = normalized_target(&span.target);
        let has_dir = target.contains('/');
        let matched =
            target == old_norm || (!has_dir && file_name(&target) == file_name(&old_norm));
        if !matched {
            continue;
        }
        let mut new_target = if has_dir {
            new_rel.to_string()
        } else {
            file_name(new_rel).to_string()
        };
        if span.target.trim_start().starts_with('/') && has_dir {
            new_target = format!("/{}", new_target);
        }
        out.push_str(&content[cursor..span.start]);
        out.push_str(&render_ref(span, &new_target));
        cursor = span.end;
    }
    out.push_str(&content[cursor..]);
    out
}

fn render_ref(span: &RefSpan, new_target: &str) -> String {
    match &span.style {
        RefStyle::Wiki { fragment, suffix } => {
            let mut text = format!("![[{}", new_target);
            if let Some(fragment) = fragment {
                text.push('#');
                text.push_str(fragment);
            }
            if let Some(suffix) = suffix {
                text.push('|');
                text.push_str(suffix);
            }
            text.push_str("]]");
            text
        }
        RefStyle::Md {
            alt,
            title,
            angle,
            encoded,
        } => {
            let needs_angle = new_target.contains([' ', '(', ')', '<', '>']);
            let dest = if *angle || (needs_angle && !*encoded) {
                format!("<{}>", new_target)
            } else if *encoded {
                new_target.replace(' ', "%20")
            } else {
                new_target.to_string()
            };
            let mut text = format!("![{}]({}", alt, dest);
            if let Some(title) = title {
                text.push(' ');
                text.push_str(title);
            }
            text.push(')');
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_classification_case_insensitive() {
        assert_eq!(AssetKind::from_path("a/b.PNG"), AssetKind::Image);
        assert_eq!(AssetKind::from_path("photo.Jpeg"), AssetKind::Image);
        assert_eq!(AssetKind::from_path("icon.svg"), AssetKind::Image);
        assert_eq!(AssetKind::from_path("doc.PDF"), AssetKind::Pdf);
        assert_eq!(AssetKind::from_path("song.mp3"), AssetKind::Audio);
        assert_eq!(AssetKind::from_path("voice.M4A"), AssetKind::Audio);
        assert_eq!(AssetKind::from_path("clip.mov"), AssetKind::Video);
        assert_eq!(AssetKind::from_path("movie.mkv"), AssetKind::Video);
        assert_eq!(AssetKind::from_path("archive.zip"), AssetKind::Other);
        assert_eq!(AssetKind::from_path("noext"), AssetKind::Other);
        assert_eq!(AssetKind::Image.label_cn(), "图片");
        assert_eq!(AssetKind::Pdf.label_cn(), "PDF");
        assert_eq!(AssetKind::Audio.label_cn(), "音频");
        assert_eq!(AssetKind::Video.label_cn(), "视频");
        assert_eq!(AssetKind::Other.label_cn(), "其他");
    }

    #[test]
    fn is_attachment_rules() {
        assert!(AssetKind::is_attachment("attachments/img.png"));
        assert!(AssetKind::is_attachment("doc.pdf"));
        assert!(AssetKind::is_attachment("data.csv"));
        assert!(!AssetKind::is_attachment("notes/a.md"));
        assert!(!AssetKind::is_attachment("notes/a.MD"));
        assert!(!AssetKind::is_attachment("table.base"));
        assert!(!AssetKind::is_attachment("board.canvas"));
        assert!(!AssetKind::is_attachment(".obsidian/config.json"));
        assert!(!AssetKind::is_attachment("notes/.hidden.png"));
        assert!(!AssetKind::is_attachment(".gitignore"));
        assert!(!AssetKind::is_attachment(""));
        assert!(!AssetKind::is_attachment("folder/"));
    }

    #[test]
    fn format_size_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(10 * 1024), "10 KB");
        assert_eq!(format_size(512 * 1024), "512 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        assert_eq!(format_size(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn extract_all_forms() {
        let content = "\
![[img.png]]
![[attachments/photo.jpg|300]]
![[doc.pdf#page=2]]
![](attachments/a.gif)
![](<attachments/my pic.png>)
![替代文本](attachments/b.webp \"标题\")
![alt](attachments/c.png 'title')
普通链接 [x](attachments/not-embed.png) 与 [[wikilink.png]] 不算
";
        assert_eq!(
            extract_asset_refs(content),
            vec![
                "img.png",
                "attachments/photo.jpg",
                "doc.pdf",
                "attachments/a.gif",
                "attachments/my pic.png",
                "attachments/b.webp",
                "attachments/c.png",
            ]
        );
    }

    #[test]
    fn extract_excludes_external_and_note_embeds() {
        let content = "\
![[某篇笔记]]
![[另一篇.md]]
![[表格.base]]
![](https://example.com/img.png)
![](http://example.com/img.png)
![](data:image/png;base64,iVBORw0KGgo=)
![[real.png]]
";
        assert_eq!(extract_asset_refs(content), vec!["real.png"]);
    }

    #[test]
    fn reference_map_three_match_modes() {
        let notes = vec![
            (
                "笔记一.md".to_string(),
                "![[attachments/exact.png]]".to_string(),
            ),
            (
                "文件夹/笔记二.md".to_string(),
                "![[byname.png]] 又引用 ![[byname.png]]".to_string(),
            ),
            (
                "文件夹/子/笔记三.md".to_string(),
                "![](../relative.png) ![](../../attachments/exact.png)".to_string(),
            ),
            ("笔记四.md".to_string(), "没有引用".to_string()),
        ];
        let attachments = vec![
            "attachments/exact.png".to_string(),
            "深处/byname.png".to_string(),
            "文件夹/relative.png".to_string(),
            "孤儿.png".to_string(),
        ];
        let map = reference_map(&notes, &attachments);
        assert_eq!(
            map["attachments/exact.png"],
            vec!["笔记一.md", "文件夹/子/笔记三.md"]
        );
        // 文件名匹配 + 同篇重复引用去重
        assert_eq!(map["深处/byname.png"], vec!["文件夹/笔记二.md"]);
        // 相对笔记所在文件夹解析
        assert_eq!(map["文件夹/relative.png"], vec!["文件夹/子/笔记三.md"]);
        // 无引用附件也出现（空列表）
        assert_eq!(map["孤儿.png"], Vec::<String>::new());
    }

    #[test]
    fn rewrite_preserves_style() {
        let content = "\
![[old.png|300]]
![[attachments/old.png]]
![说明](attachments/old.png \"标题\")
![](old.png)
![](<attachments/old.png>)
![[other.png]]
![[笔记]]
";
        let rewritten = rewrite_asset_refs(content, "attachments/old.png", "图片/new name.png");
        assert_eq!(
            rewritten,
            "\
![[new name.png|300]]
![[图片/new name.png]]
![说明](<图片/new name.png> \"标题\")
![](<new name.png>)
![](<图片/new name.png>)
![[other.png]]
![[笔记]]
"
        );
    }

    #[test]
    fn rewrite_no_match_returns_original() {
        let content = "![[a.png]] 正文 ![](https://example.com/b.png)";
        assert_eq!(
            rewrite_asset_refs(content, "attachments/x.png", "attachments/y.png"),
            content
        );
    }

    #[test]
    fn rewrite_encoded_and_fragment() {
        let content = "![](attachments/my%20pic.png) ![[attachments/doc.pdf#page=3]]";
        assert_eq!(
            rewrite_asset_refs(content, "attachments/my pic.png", "attachments/new pic.png"),
            "![](attachments/new%20pic.png) ![[attachments/doc.pdf#page=3]]"
        );
        assert_eq!(
            rewrite_asset_refs(content, "attachments/doc.pdf", "文件/手册.pdf"),
            "![](attachments/my%20pic.png) ![[文件/手册.pdf#page=3]]"
        );
    }

    #[test]
    fn pasted_image_name_dates() {
        // 1970-01-01T00:00:00Z → UTC+8 为同日 08:00
        assert_eq!(
            pasted_image_name(0, "png"),
            "attachments/粘贴图片-19700101-080000.png"
        );
        // 2025-01-01T00:00:00Z
        assert_eq!(
            pasted_image_name(1_735_689_600, ".PNG"),
            "attachments/粘贴图片-20250101-080000.png"
        );
        // 2024-02-29T16:00:00Z → UTC+8 跨到 3 月 1 日 00:00（闰年）
        assert_eq!(
            pasted_image_name(1_709_222_400, "jpg"),
            "attachments/粘贴图片-20240301-000000.jpg"
        );
        // 2026-12-23T10:37:29Z → UTC+8 18:37:29
        assert_eq!(
            pasted_image_name(1_798_022_249, ""),
            "attachments/粘贴图片-20261223-183729.png"
        );
    }
}
