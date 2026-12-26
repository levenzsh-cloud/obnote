//! The clipboard's HTML flavor, beyond what stock GPUI 0.3 reads or
//! writes (it carries only plain text, images and file paths).
//! macOS: `public.html` on the general pasteboard via the ObjC
//! runtime directly (no new crate; GPUI already links AppKit).
//! Windows: the registered `HTML Format` (CF_HTML) via user32 FFI,
//! the same no-crate pattern as `secrets.rs` advapi32. Linux: no
//! native path yet — HTML paste falls back to text/Markdown there
//! (stated in docs/qdoc.md).

/// HTML other apps copied beside the text, if any. Size-capped by
/// the caller before parsing.
#[cfg(target_os = "macos")]
pub fn read_html() -> Option<String> {
    mac::read_html()
}

#[cfg(windows)]
pub fn read_html() -> Option<String> {
    win::read_html().map(|s| crate::clip_html::cf_html_page(&s))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn read_html() -> Option<String> {
    None
}

/// Put text + HTML on the clipboard together. False when the native
/// write failed (caller falls back to GPUI's text-only write).
#[cfg(target_os = "macos")]
pub fn write_text_html(text: &str, html_page: &str) -> bool {
    mac::write_text_html(text, html_page)
}

#[cfg(windows)]
pub fn write_text_html(text: &str, html_page: &str) -> bool {
    // Windows wants the CF_HTML envelope, not a bare page; the
    // caller passes the fragment wrapped as a page, so unwrap the
    // fragment markers back out when present.
    let fragment = html_page
        .split("<!--StartFragment-->")
        .nth(1)
        .and_then(|rest| rest.split("<!--EndFragment-->").next())
        .unwrap_or(html_page);
    win::write_text_html(text, &crate::clip_html::cf_html(fragment))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn write_text_html(_text: &str, _html_page: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CString};

    #[link(name = "objc")]
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend(receiver: *mut c_void, sel: *mut c_void, ...) -> *mut c_void;
    }

    type Msg0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type Msg1 = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
    type Msg2 =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
    type MsgBytes =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const u8, usize, usize) -> *mut c_void;

    unsafe fn class(name: &str) -> *mut c_void {
        let c = CString::new(name).unwrap();
        objc_getClass(c.as_ptr())
    }

    unsafe fn sel(name: &str) -> *mut c_void {
        let c = CString::new(name).unwrap();
        sel_registerName(c.as_ptr())
    }

    unsafe fn msg0(recv: *mut c_void, name: &str) -> *mut c_void {
        let f: Msg0 = std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel(name))
    }

    unsafe fn msg1(recv: *mut c_void, name: &str, a: *mut c_void) -> *mut c_void {
        let f: Msg1 = std::mem::transmute(objc_msgSend as *const c_void);
        f(recv, sel(name), a)
    }

    /// An autoreleased NSString from UTF-8 bytes (NSUTF8StringEncoding=4).
    unsafe fn ns_string(s: &str) -> *mut c_void {
        let alloc = msg0(class("NSString"), "alloc");
        let f: MsgBytes = std::mem::transmute(objc_msgSend as *const c_void);
        let init = f(
            alloc,
            sel("initWithBytes:length:encoding:"),
            s.as_ptr(),
            s.len(),
            4,
        );
        msg0(init, "autorelease")
    }

    unsafe fn pasteboard() -> *mut c_void {
        msg0(class("NSPasteboard"), "generalPasteboard")
    }

    pub fn read_html() -> Option<String> {
        unsafe {
            let pb = pasteboard();
            if pb.is_null() {
                return None;
            }
            for ty in ["public.html", "Apple HTML pasteboard type"] {
                let s = msg1(pb, "stringForType:", ns_string(ty));
                if s.is_null() {
                    continue;
                }
                let p = msg0(s, "UTF8String") as *const c_char;
                if p.is_null() {
                    continue;
                }
                let html = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                if !html.trim().is_empty() {
                    return Some(html);
                }
            }
            None
        }
    }

    pub fn write_text_html(text: &str, html_page: &str) -> bool {
        unsafe {
            let pb = pasteboard();
            if pb.is_null() {
                return false;
            }
            msg0(pb, "clearContents");
            let f: Msg2 = std::mem::transmute(objc_msgSend as *const c_void);
            // NSPasteboardTypeString is public.utf8-plain-text.
            let ok_text = f(
                pb,
                sel("setString:forType:"),
                ns_string(text),
                ns_string("public.utf8-plain-text"),
            );
            let ok_html = f(
                pb,
                sel("setString:forType:"),
                ns_string(html_page),
                ns_string("public.html"),
            );
            !ok_text.is_null() && !ok_html.is_null()
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalSize(mem: *mut c_void) -> usize;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    fn html_format() -> u32 {
        let name: Vec<u16> = "HTML Format\0".encode_utf16().collect();
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    pub fn read_html() -> Option<String> {
        unsafe {
            let fmt = html_format();
            if fmt == 0 || OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let mut out = None;
            let mem = GetClipboardData(fmt);
            if !mem.is_null() {
                let ptr = GlobalLock(mem) as *const u8;
                if !ptr.is_null() {
                    let len = GlobalSize(mem);
                    let bytes = std::slice::from_raw_parts(ptr, len);
                    let end = bytes.iter().position(|b| *b == 0).unwrap_or(len);
                    out = Some(String::from_utf8_lossy(&bytes[..end]).into_owned());
                    GlobalUnlock(mem);
                }
            }
            CloseClipboard();
            out.filter(|h| !h.trim().is_empty())
        }
    }

    unsafe fn set_bytes(format: u32, bytes: &[u8]) -> bool {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if mem.is_null() {
            return false;
        }
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        GlobalUnlock(mem);
        if SetClipboardData(format, mem).is_null() {
            GlobalFree(mem);
            return false;
        }
        true // ownership passed to the system
    }

    pub fn write_text_html(text: &str, cf_html: &str) -> bool {
        unsafe {
            let fmt = html_format();
            if fmt == 0 || OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            let mut ok = EmptyClipboard() != 0;
            if ok {
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                wide.push(0);
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                ok = set_bytes(CF_UNICODETEXT, bytes);
            }
            if ok {
                let mut bytes = cf_html.as_bytes().to_vec();
                bytes.push(0);
                ok = set_bytes(fmt, &bytes);
            }
            CloseClipboard();
            ok
        }
    }
}
