#![windows_subsystem = "windows"]

mod app;
mod avatar_loader;
mod config;
mod converter;
mod easing;
mod graphics;
mod updater;

use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn main() {
    updater::cleanup_old_binary();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = RoInitialize(RO_INIT_SINGLETHREADED);
        if hr.is_err() {
            return;
        }
        let _ = OleInitialize(None);
    }

    if let Err(e) = app::run_app() {
        let title = to_wide(config::APP_TITLE);
        let msg = to_wide(&format!("Ошибка запуска интерфейса:\n{e}"));
        unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(msg.as_ptr()),
                windows::core::PCWSTR(title.as_ptr()),
                MB_ICONERROR | MB_OK,
            );
        }
    }

    unsafe {
        OleUninitialize();
        RoUninitialize();
    }
}
