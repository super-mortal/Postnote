//! Win32 system clipboard UTF-16 (`CF_UNICODETEXT`) read/write helpers.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use crate::buffer::{normalize_newlines, to_crlf};

/// Write UTF-8 text into the Windows system clipboard as `CF_UNICODETEXT` (CRLF).
pub fn clipboard_set_text(hwnd: HWND, text: &str) -> bool {
    let crlf = to_crlf(text);
    let mut wide: Vec<u16> = crlf.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let result = (|| -> bool {
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let locked = GlobalLock(hmem);
            if locked.is_null() {
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), locked.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(hmem);

            if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_err() {
                // Only free on failure; OS takes ownership on success.
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            true
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Read UTF-16 text (`CF_UNICODETEXT`) from the Windows system clipboard (LF-normalized).
pub fn clipboard_get_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            if handle.0.is_null() {
                return None;
            }
            let hglobal = HGLOBAL(handle.0);
            let locked = GlobalLock(hglobal);
            if locked.is_null() {
                return None;
            }
            let ptr = locked.cast::<u16>();
            let mut len = 0usize;
            // Safety cap at 4M code units (~8 MB) to guard against malformed clipboard blocks.
            const MAX_UNITS: usize = 4 * 1024 * 1024;
            while len < MAX_UNITS && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let decoded = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(normalize_newlines(&decoded))
        })();
        let _ = CloseClipboard();
        result
    }
}
