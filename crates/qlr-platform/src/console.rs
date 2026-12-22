//! 终端输出：把帮助/版本/错误写到父控制台。
//!
//! 程序是 GUI 子系统（`#![windows_subsystem = "windows"]`，避免双击预览时闪黑框），
//! 默认没有可用的 stdout/stderr。这里在需要输出文本时尝试
//! `AttachConsole(ATTACH_PARENT_PROCESS)` 挂到父控制台：
//! - 从 cmd / PowerShell 等控制台宿主启动：附上父控制台，用 `WriteConsoleW` 直接打印；
//! - 双击或从没有控制台的启动器启动：`AttachConsole` 失败，直接返回 false，
//!   调用方仍把内容写进 %TEMP%\FilePreview.log，不弹窗、不闪黑框。

use std::os::windows::io::AsRawHandle;
use std::sync::OnceLock;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, WriteConsoleW};

/// 是否已成功附着到父控制台（整个进程只尝试一次）。
fn attached() -> bool {
    static ATTACHED: OnceLock<bool> = OnceLock::new();
    *ATTACHED.get_or_init(|| unsafe { AttachConsole(ATTACH_PARENT_PROCESS).is_ok() })
}

/// 输出一段文本到父控制台（末尾补换行，多行文本按 CRLF 规范化）。
/// 返回 `true` 表示确实写到终端。
///
/// 没有父控制台或输出失败时返回 `false`，不报错、不弹窗。
pub fn write_line(text: &str) -> bool {
    if !attached() {
        return false;
    }
    // 用 "CONOUT$" 打开当前控制台输出而不是继承的 std 句柄：
    // GUI 子系统启动时 std 句柄常常无效，打开控制台设备能稳定拿到真正的终端。
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
    else {
        return false;
    };
    let handle = HANDLE(file.as_raw_handle());
    let mut buf: Vec<u16> = Vec::with_capacity(text.len() + 2);
    let mut prev_cr = false;
    for ch in text.chars() {
        match ch {
            '\n' if !prev_cr => {
                buf.push(b'\r' as u16);
                buf.push(b'\n' as u16);
            }
            _ => {
                prev_cr = ch == '\r';
                let mut tmp = [0u16; 2];
                buf.extend_from_slice(ch.encode_utf16(&mut tmp));
            }
        }
    }
    if !text.ends_with('\n') {
        buf.push(b'\r' as u16);
        buf.push(b'\n' as u16);
    }
    let mut written = 0u32;
    unsafe { WriteConsoleW(handle, &buf, Some(&mut written), None).is_ok() }
}
