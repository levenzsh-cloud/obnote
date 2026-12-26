//! Pasted/dropped image validation, normalization and cropping.
//!
//! Clipboard image bytes arrive from GPUI's platform clipboard
//! (macOS NSPasteboard PNG/TIFF, Windows CF_DIB→BMP plus registered
//! PNG/JPEG formats, Linux Wayland image offers), so no extra FFI
//! is needed here — this module decides what may land in the vault
//! attachment folder and performs the crop re-encode. Format is
//! sniffed from magic bytes, never trusted from the source: a
//! TIFF screenshot must not be saved as `.png` (the old .md paste
//! path did exactly that for unknown formats).

use std::io::Cursor;

/// Hard cap for one pasted/dropped image. Screenshots are a few MB;
/// anything past this is a mistake or an attack on the vault.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Decoded-pixel cap (decompression-bomb guard for crop/normalize).
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
pub const MAX_IMAGE_SIDE: u32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImgKind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Svg,
}

impl ImgKind {
    pub fn ext(self) -> &'static str {
        match self {
            ImgKind::Png => "png",
            ImgKind::Jpeg => "jpg",
            ImgKind::Gif => "gif",
            ImgKind::Webp => "webp",
            ImgKind::Bmp => "bmp",
            ImgKind::Tiff => "tiff",
            ImgKind::Svg => "svg",
        }
    }
    pub fn is_raster(self) -> bool {
        self != ImgKind::Svg
    }
}

/// Format from magic bytes (SVG: text sniff). None = not an image
/// we accept, whatever the clipboard or file name claimed.
pub fn sniff(bytes: &[u8]) -> Option<ImgKind> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some(ImgKind::Png);
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(ImgKind::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImgKind::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImgKind::Webp);
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        return Some(ImgKind::Bmp);
    }
    if bytes.starts_with(&[0x49, 0x49, 0x2a, 0x00]) || bytes.starts_with(&[0x4d, 0x4d, 0x00, 0x2a])
    {
        return Some(ImgKind::Tiff);
    }
    // SVG is text: optional BOM / XML prolog / comments, then <svg.
    // A <script> inside makes it an active document, not an image —
    // reject rather than store something other renderers execute.
    let head = &bytes[..bytes.len().min(4096)];
    if let Ok(text) = std::str::from_utf8(head) {
        let t = text.trim_start_matches('\u{feff}').trim_start();
        if (t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--"))
            && text.contains("<svg")
        {
            let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
            if lower.contains("<script") {
                return None;
            }
            return Some(ImgKind::Svg);
        }
    }
    None
}

/// Pixel size from the header only (no full decode). None for SVG
/// or unreadable headers.
pub fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.into_dimensions().ok()
}

/// Header-only pixel size for a file on disk (crop-attr display).
pub fn dimensions_of_path(path: &std::path::Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn check_pixels(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        return Err(format!("图片尺寸异常（{w}×{h}），未保存"));
    }
    if u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
        return Err(format!("图片像素过多（{w}×{h}），未保存"));
    }
    Ok(())
}

/// Validate clipboard/dropped bytes and return what should be
/// stored: `(bytes, ext)`. TIFF/BMP (screenshot/clipboard-native
/// formats other tools render poorly) are re-encoded to PNG;
/// PNG/JPEG/GIF/WebP/SVG keep their original bytes untouched.
pub fn prepare_for_vault(bytes: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    if bytes.is_empty() {
        return Err("剪贴板图片为空".into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "图片过大（{:.1} MB，上限 {} MB），未保存",
            bytes.len() as f64 / 1_048_576.0,
            MAX_IMAGE_BYTES / 1_048_576
        ));
    }
    let kind =
        sniff(bytes).ok_or("剪贴板内容不是受支持的图片格式（PNG/JPEG/GIF/WebP/BMP/TIFF/SVG）")?;
    if kind.is_raster() {
        let (w, h) = dimensions(bytes).ok_or("图片文件损坏，无法读取尺寸，未保存")?;
        check_pixels(w, h)?;
    }
    match kind {
        ImgKind::Bmp | ImgKind::Tiff => {
            let img = decode(bytes)?;
            Ok((encode_png(&img)?, "png"))
        }
        _ => Ok((bytes.to_vec(), kind.ext())),
    }
}

fn decode(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("图片解码失败：{e}"))?;
    // Bound allocation before decode: the header dimensions were
    // already checked, but a lying header must not OOM the app.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    let mut reader = reader;
    reader.limits(limits);
    reader.decode().map_err(|e| format!("图片解码失败：{e}"))
}

fn encode_png(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("图片编码失败：{e}"))?;
    Ok(out.into_inner())
}

fn encode_jpeg(img: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let rgb = img.to_rgb8();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
    rgb.write_with_encoder(enc)
        .map_err(|e| format!("图片编码失败：{e}"))?;
    Ok(out.into_inner())
}

/// Crop rectangle as [left, top, right, bottom] fractions of the
/// full image (the DocxXML `image.crop` convention), clamped to a
/// sane minimum size so a stray drag cannot make it vanish.
pub fn clamp_crop(rect: [f32; 4]) -> [f32; 4] {
    const MIN: f32 = 0.02;
    let l = rect[0].clamp(0., 1. - MIN);
    let t = rect[1].clamp(0., 1. - MIN);
    let r = rect[2].clamp(l + MIN, 1.);
    let b = rect[3].clamp(t + MIN, 1.);
    [l, t, r, b]
}

/// Resize `rect` to the target pixel aspect (w/h) around its
/// center, shrinking to fit inside the image. `nat` is the natural
/// pixel size — fractions alone don't know the aspect.
pub fn crop_with_ratio(rect: [f32; 4], ratio: f32, nat: (u32, u32)) -> [f32; 4] {
    let (nw, nh) = (nat.0.max(1) as f32, nat.1.max(1) as f32);
    let rect = clamp_crop(rect);
    let cx = (rect[0] + rect[2]) / 2.;
    let cy = (rect[1] + rect[3]) / 2.;
    // Current size in pixels; keep the larger dimension, derive
    // the other from the ratio, then shrink to fit the frame.
    let mut w_px = (rect[2] - rect[0]) * nw;
    let mut h_px = w_px / ratio.max(0.01);
    if h_px > nh {
        h_px = nh;
        w_px = h_px * ratio;
    }
    if w_px > nw {
        w_px = nw;
        h_px = w_px / ratio.max(0.01);
    }
    let (wf, hf) = (w_px / nw, h_px / nh);
    let l = (cx - wf / 2.).clamp(0., 1. - wf);
    let t = (cy - hf / 2.).clamp(0., 1. - hf);
    clamp_crop([l, t, l + wf, t + hf])
}

/// Drag one corner (0=TL, 1=TR, 2=BR, 3=BL) of `rect` to fraction
/// point `to`; with `ratio` the opposite corner stays anchored and
/// the dragged corner follows the ratio. Pure geometry, unit
/// tested — the UI only feeds pointer fractions in.
pub fn crop_drag_corner(
    rect: [f32; 4],
    corner: usize,
    to: (f32, f32),
    ratio: Option<f32>,
    nat: (u32, u32),
) -> [f32; 4] {
    let (nw, nh) = (nat.0.max(1) as f32, nat.1.max(1) as f32);
    let mut r = clamp_crop(rect);
    let x = to.0.clamp(0., 1.);
    let y = to.1.clamp(0., 1.);
    match corner {
        0 => {
            r[0] = x;
            r[1] = y;
        }
        1 => {
            r[2] = x;
            r[1] = y;
        }
        2 => {
            r[2] = x;
            r[3] = y;
        }
        _ => {
            r[0] = x;
            r[3] = y;
        }
    }
    // Keep edges ordered with a minimum span around the anchor.
    const MIN: f32 = 0.02;
    if r[2] - r[0] < MIN {
        if corner == 0 || corner == 3 {
            r[0] = r[2] - MIN;
        } else {
            r[2] = r[0] + MIN;
        }
    }
    if r[3] - r[1] < MIN {
        if corner == 0 || corner == 1 {
            r[1] = r[3] - MIN;
        } else {
            r[3] = r[1] + MIN;
        }
    }
    if let Some(ratio) = ratio {
        // Derive height from the dragged width (in pixels), growing
        // away from the anchored horizontal edge; if that leaves
        // the frame, derive width from the available height.
        let w_px = (r[2] - r[0]) * nw;
        let mut h_px = w_px / ratio.max(0.01);
        let top_anchored = corner == 2 || corner == 3;
        let avail_h = if top_anchored {
            (1. - r[1]) * nh
        } else {
            r[3] * nh
        };
        if h_px > avail_h {
            h_px = avail_h;
            let w2 = h_px * ratio;
            if corner == 0 || corner == 3 {
                r[0] = r[2] - w2 / nw;
            } else {
                r[2] = r[0] + w2 / nw;
            }
        }
        if top_anchored {
            r[3] = r[1] + h_px / nh;
        } else {
            r[1] = r[3] - h_px / nh;
        }
    }
    clamp_crop(r)
}

/// Move the whole rect by a fraction delta, staying in frame.
pub fn crop_move(rect: [f32; 4], dx: f32, dy: f32) -> [f32; 4] {
    let r = clamp_crop(rect);
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    let l = (r[0] + dx).clamp(0., 1. - w);
    let t = (r[1] + dy).clamp(0., 1. - h);
    [l, t, l + w, t + h]
}

/// Crop the stored image file's bytes to `rect`, returning the new
/// file's `(bytes, ext, pixel_w, pixel_h)`. JPEG stays JPEG
/// (re-encoded q92); everything else becomes PNG (animated GIF /
/// WebP keep only the first frame — the original file is kept, so
/// nothing is lost from the vault).
pub fn crop_image(
    bytes: &[u8],
    rect: [f32; 4],
) -> Result<(Vec<u8>, &'static str, u32, u32), String> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("原图过大，未裁剪".into());
    }
    let kind = sniff(bytes).ok_or("原图不是受支持的图片格式")?;
    if !kind.is_raster() {
        return Err("SVG 图片不支持裁剪".into());
    }
    let (w, h) = dimensions(bytes).ok_or("原图损坏，无法读取尺寸")?;
    check_pixels(w, h)?;
    let rect = clamp_crop(rect);
    let x = (rect[0] * w as f32).floor() as u32;
    let y = (rect[1] * h as f32).floor() as u32;
    let cw = (((rect[2] - rect[0]) * w as f32).round() as u32).clamp(1, w - x);
    let ch = (((rect[3] - rect[1]) * h as f32).round() as u32).clamp(1, h - y);
    let img = decode(bytes)?;
    let cropped = img.crop_imm(x, y, cw, ch);
    let (out, ext) = if kind == ImgKind::Jpeg {
        (encode_jpeg(&cropped)?, "jpg")
    } else {
        (encode_png(&cropped)?, "png")
    };
    Ok((out, ext, cw, ch))
}

/// A gradient test/demo PNG (also the crop demo's staged image —
/// binary fixtures cannot ride snapshot pushes, so it is generated
/// at runtime like the sample 多维表).
pub fn demo_png(w: u32, h: u32) -> Vec<u8> {
    let img = image::ImageBuffer::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w.max(1) as f32, y as f32 / h.max(1) as f32);
        image::Rgb([
            (40. + 180. * fx) as u8,
            (90. + 120. * fy) as u8,
            (200. - 130. * fx) as u8,
        ])
    });
    let mut out = Cursor::new(Vec::new());
    let _ = image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

/// File-name stem for a cropped copy: `原名-裁剪` (collision
/// suffixing happens at save time).
pub fn cropped_stem(file_name: &str) -> String {
    let stem = file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name);
    format!("{stem}-裁剪")
}

/// First free `folder/file` rel path, suffixing ` 2`, ` 3`, … on
/// collision (Obsidian's naming). `exists` is injected for tests.
pub fn unique_attachment_rel(folder: &str, file: &str, exists: impl Fn(&str) -> bool) -> String {
    let file = sanitize_file_name(file);
    let rel = format!("{folder}/{file}");
    if !exists(&rel) {
        return rel;
    }
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (file.clone(), String::new()),
    };
    for n in 2.. {
        let rel = format!("{folder}/{stem} {n}{ext}");
        if !exists(&rel) {
            return rel;
        }
    }
    unreachable!()
}

/// A dropped/clipboard file name reduced to one safe path segment:
/// no separators, no leading dots, no control characters.
pub fn sanitize_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "附件".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        demo_png(w, h)
    }

    #[test]
    fn sniff_magic_bytes_not_names() {
        assert_eq!(sniff(&png_bytes(4, 4)), Some(ImgKind::Png));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]), Some(ImgKind::Jpeg));
        assert_eq!(sniff(b"GIF89a...."), Some(ImgKind::Gif));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBP"), Some(ImgKind::Webp));
        assert_eq!(sniff(&[0x49, 0x49, 0x2a, 0x00, 8, 0]), Some(ImgKind::Tiff));
        assert_eq!(sniff(b"<svg xmlns='x'></svg>"), Some(ImgKind::Svg));
        assert_eq!(
            sniff(b"<?xml version='1.0'?><svg></svg>"),
            Some(ImgKind::Svg)
        );
        // Active SVG and plain text are not images.
        assert_eq!(sniff(b"<svg><script>alert(1)</script></svg>"), None);
        assert_eq!(sniff("你好，世界".as_bytes()), None);
        assert_eq!(sniff(&[]), None);
    }

    #[test]
    fn prepare_keeps_png_and_rejects_junk_and_oversize() {
        let png = png_bytes(8, 6);
        let (out, ext) = prepare_for_vault(&png).unwrap();
        assert_eq!(ext, "png");
        assert_eq!(out, png, "original bytes untouched");
        assert!(prepare_for_vault(b"not an image").is_err());
        assert!(prepare_for_vault(&[]).is_err());
        let big = vec![0u8; MAX_IMAGE_BYTES + 1];
        assert!(prepare_for_vault(&big).is_err());
        // Corrupt PNG (magic ok, header broken) is rejected, not stored.
        let mut bad = png_bytes(8, 6);
        bad.truncate(20);
        assert!(prepare_for_vault(&bad).is_err());
    }

    #[test]
    fn prepare_converts_bmp_to_png() {
        let img = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(
            6,
            4,
            image::Rgb([200, 30, 30]),
        ));
        let mut bmp = Cursor::new(Vec::new());
        img.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let (out, ext) = prepare_for_vault(&bmp.into_inner()).unwrap();
        assert_eq!(ext, "png");
        assert_eq!(sniff(&out), Some(ImgKind::Png));
        assert_eq!(dimensions(&out), Some((6, 4)));
    }

    #[test]
    fn crop_geometry_clamps_and_ratios() {
        assert_eq!(clamp_crop([-1., -1., 2., 2.]), [0., 0., 1., 1.]);
        let r = clamp_crop([0.5, 0.5, 0.51, 0.51]);
        assert!(r[2] - r[0] >= 0.019 && r[3] - r[1] >= 0.019);
        // 1:1 on a 400x200 image: square in pixels, centered.
        let sq = crop_with_ratio([0., 0., 1., 1.], 1., (400, 200));
        let (w, h) = ((sq[2] - sq[0]) * 400., (sq[3] - sq[1]) * 200.);
        assert!((w - h).abs() < 1., "{w} vs {h}");
        assert!((sq[0] - 0.25).abs() < 0.01 && sq[1].abs() < 0.01);
        // 16:9 from a small rect keeps center and ratio.
        let wide = crop_with_ratio([0.4, 0.4, 0.6, 0.6], 16. / 9., (1600, 900));
        let (w, h) = ((wide[2] - wide[0]) * 1600., (wide[3] - wide[1]) * 900.);
        assert!((w / h - 16. / 9.).abs() < 0.01);
        // Corner drags: free and ratio-locked, anchored opposite.
        let d = crop_drag_corner([0.1, 0.1, 0.9, 0.9], 2, (0.5, 0.6), None, (100, 100));
        assert_eq!(d, [0.1, 0.1, 0.5, 0.6]);
        let d = crop_drag_corner([0., 0., 0.5, 0.5], 2, (0.8, 0.2), Some(1.), (200, 100));
        let (w, h) = ((d[2] - d[0]) * 200., (d[3] - d[1]) * 100.);
        assert!((w - h).abs() < 1., "ratio drag {w} vs {h}");
        assert_eq!((d[0], d[1]), (0., 0.), "TL anchored");
        // Dragging past the frame clamps instead of inverting.
        let d = crop_drag_corner([0.2, 0.2, 0.8, 0.8], 0, (0.95, 0.95), None, (100, 100));
        assert!(d[2] - d[0] >= 0.019 && d[3] - d[1] >= 0.019 && d[0] < d[2]);
        // Move clamps at edges, size preserved.
        let m = crop_move([0.1, 0.1, 0.4, 0.5], 0.9, -0.9);
        assert!((m[2] - m[0] - 0.3).abs() < 1e-6 && (m[1]).abs() < 1e-6);
    }

    #[test]
    fn crop_image_pixels_and_format() {
        let png = png_bytes(100, 50);
        let (out, ext, w, h) = crop_image(&png, [0.25, 0.2, 0.75, 0.8]).unwrap();
        assert_eq!((ext, w, h), ("png", 50, 30));
        assert_eq!(dimensions(&out), Some((50, 30)));
        // Full-frame crop is allowed; SVG and junk are not.
        assert!(crop_image(&png, [0., 0., 1., 1.]).is_ok());
        assert!(crop_image(b"<svg></svg>", [0., 0., 1., 1.]).is_err());
        assert!(crop_image(b"junk", [0., 0., 1., 1.]).is_err());
        // JPEG stays JPEG.
        let img = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(
            40,
            40,
            image::Rgb([10, 120, 200]),
        ));
        let mut jpg = Cursor::new(Vec::new());
        img.write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        let (out, ext, w, h) = crop_image(&jpg.into_inner(), [0., 0., 0.5, 0.5]).unwrap();
        assert_eq!((ext, w, h), ("jpg", 20, 20));
        assert_eq!(sniff(&out), Some(ImgKind::Jpeg));
    }

    #[test]
    fn attachment_naming_collisions_and_sanitize() {
        let taken = ["附件/图.png", "附件/图 2.png"];
        assert_eq!(
            unique_attachment_rel("附件", "图.png", |r| taken.contains(&r)),
            "附件/图 3.png"
        );
        assert_eq!(
            unique_attachment_rel("附件", "新.png", |_| false),
            "附件/新.png"
        );
        assert_eq!(
            unique_attachment_rel("附件", "无扩展", |r| r == "附件/无扩展"),
            "附件/无扩展 2"
        );
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name(".hidden.png"), "hidden.png");
        assert_eq!(sanitize_file_name("a:b*c?.png"), "abc.png");
        assert_eq!(sanitize_file_name("..."), "附件");
    }

    #[test]
    fn cropped_stem_names() {
        assert_eq!(cropped_stem("截图.png"), "截图-裁剪");
        assert_eq!(cropped_stem("a.b.jpg"), "a.b-裁剪");
        assert_eq!(cropped_stem("noext"), "noext-裁剪");
    }
}
