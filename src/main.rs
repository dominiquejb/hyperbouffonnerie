//! Hyperbouffonnerie: a small soundboard. Press the trigger, then a sound's key, and after a
//! short delay the sound plays in your headphones and into the virtual cable.

#![windows_subsystem = "windows"]

mod config;
mod keys;
mod player;
mod ui;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

fn main() {
    // Only one copy may run. Starting it again just shows the existing window.
    let _mutex = unsafe { CreateMutexW(None, false, w!(r"Local\Hyperbouffonnerie.SingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            if let Ok(existing) = FindWindowW(ui::CLASS, PCWSTR::null()) {
                let _ = AllowSetForegroundWindow(u32::MAX);
                let _ = PostMessageW(Some(existing), ui::WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    let start_hidden = std::env::args().any(|a| a == "--tray");
    let path = config::path();
    config::adopt_old_settings(&path);
    let result = config::Config::load(&path).and_then(|c| ui::run(c, path, start_hidden).map_err(|e| e.to_string()));
    if let Err(e) = result {
        unsafe { MessageBoxW(None, &HSTRING::from(e), w!("Hyperbouffonnerie"), MB_OK | MB_ICONERROR) };
        std::process::exit(1);
    }
}
