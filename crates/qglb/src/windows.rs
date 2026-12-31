//! A Windows app has no console, so messages and crashes go to `log.txt`, next to the
//! settings in `%APPDATA%\qglb`.

use std::{fs::File, os::windows::io::IntoRawHandle, os::windows::raw::HANDLE};

const STD_ERROR_HANDLE: u32 = -12_i32 as u32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetStdHandle(which: u32, handle: HANDLE) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(owner: HANDLE, text: *const u16, title: *const u16, kind: u32) -> i32;
}

const MB_ICONERROR: u32 = 0x10;

/// Shows a message box, and waits until it is closed.
pub fn show_error(message: &str) {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (text, title) = (wide(message), wide("qglb"));
    // SAFETY: both strings end with a zero and live until the call returns.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR,
        )
    };
}

/// Starts a new log. Call this first, while there is only one thread.
pub fn log_to_file() {
    let Some(folder) = crate::settings::folder() else {
        return;
    };
    let _ = std::fs::create_dir_all(&folder);
    // A second window started now would take over the log, which is fine.
    let Ok(file) = File::create(folder.join("log.txt")) else {
        return;
    };
    // SAFETY: the handle is valid and never closed, and no other thread is running.
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, file.into_raw_handle());
        std::env::set_var("NO_COLOR", "1");
        if std::env::var_os("RUST_BACKTRACE").is_none() {
            std::env::set_var("RUST_BACKTRACE", "1");
        }
    }
    eprintln!("qglb {}", env!("CARGO_PKG_VERSION"));
}
