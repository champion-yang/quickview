//! 剪贴板操作：复制文本（CF_UNICODETEXT）与文件列表（CF_HDROP，类 QuickLook 的 Ctrl+C 复制文件）。

use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::BOOL;

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let ok = (|| -> bool {
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) else {
                return false;
            };
            let p = GlobalLock(h);
            if p.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            let _ = GlobalUnlock(h);
            SetClipboardData(format, Some(HANDLE(h.0))).is_ok()
        })();
        let _ = CloseClipboard();
        ok
    }
}

/// 复制纯文本到剪贴板（UTF-16，结尾 NUL）。
pub fn copy_text(text: &str) -> bool {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    set_clipboard_bytes(CF_UNICODETEXT, bytes)
}

/// 复制文件列表到剪贴板（CF_HDROP），可在资源管理器中 Ctrl+V 粘贴文件。
pub fn copy_files(paths: &[&Path]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        let s = p.to_string_lossy().replace('/', "\\");
        wide.extend(s.encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let header = std::mem::size_of::<DROPFILES>();
    let body_len = wide.len() * 2;
    let mut buf = vec![0u8; header + body_len];
    unsafe {
        let df = buf.as_mut_ptr() as *mut DROPFILES;
        (*df).pFiles = header as u32;
        (*df).fWide = BOOL(1);
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            buf.as_mut_ptr().add(header),
            body_len,
        );
    }
    set_clipboard_bytes(CF_HDROP, &buf)
}
