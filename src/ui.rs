//! The window, the tray icon and the trigger flow, all on one thread.
//!
//! Sending a message to a control can call straight back into `wndproc`, so no
//! `RefCell` borrow may be held across a `send` or any other window call.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::config::{Config, DeviceRef, MAX_MS, Sound};
use crate::keys::{self, Bind};
use crate::player::{self, Target};

pub const CLASS: PCWSTR = w!("Hyperbouffonnerie.Main");
/// Sent by a second copy of the program.
pub const WM_APP_SHOW: u32 = WM_APP;
const WM_APP_TRAY: u32 = WM_APP + 1;
/// wParam: playback number. lParam: 0, or a boxed error message.
const WM_APP_DONE: u32 = WM_APP + 2;

const TIMER_WAIT: usize = 1;
const TIMER_SAVE: usize = 2;

const LABEL: i32 = -1;
const PHONES: i32 = 100;
const I_HEAR: i32 = 101;
const I_HEAR_PCT: i32 = 102;
const CABLE: i32 = 103;
const THEY_HEAR: i32 = 104;
const THEY_HEAR_PCT: i32 = 105;
const TRIGGER: i32 = 106;
const WAIT: i32 = 107;
const DELAY: i32 = 108;
const LIST: i32 = 109;
const KEY: i32 = 110;
const VOLUME: i32 = 111;
const VOLUME_PCT: i32 = 112;
const PREVIEW: i32 = 113;
const REMOVE: i32 = 114;
const ADD: i32 = 115;
const TICK: i32 = 116;
const AUTOSTART: i32 = 117;
const STATUS: i32 = 118;
const SETTINGS_LINK: i32 = 119;

const MENU_OPEN: usize = 1;
const MENU_STOP: usize = 2;
const MENU_EXIT: usize = 3;

const WINDOW_STYLE_: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);
const CLIENT: (i32, i32) = (560, 474);

const TBM_GETPOS: u32 = WM_USER;
const AUDIO_FILES: [&str; 6] = ["mp3", "wav", "flac", "m4a", "wma", "aac"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Label,
    Value,
    Combo,
    Slider,
    KeyBox,
    Number,
    List,
    Button,
    Check,
    Link,
}

/// Every control: id, kind, text, x, y, width, height (at 100% scaling), in tab order.
#[rustfmt::skip]
const LAYOUT: &[(i32, Kind, &str, i32, i32, i32, i32)] = &[
    (LABEL,         Kind::Label,  "I hear on",          16,  16,  74, 24),
    (PHONES,        Kind::Combo,  "",                   92,  16, 230, 300),
    (I_HEAR,        Kind::Slider, "",                  330,  16, 170, 26),
    (I_HEAR_PCT,    Kind::Value,  "",                  502,  16,  42, 24),
    (LABEL,         Kind::Label,  "They hear on",       16,  50,  74, 24),
    (CABLE,         Kind::Combo,  "",                   92,  50, 230, 300),
    (THEY_HEAR,     Kind::Slider, "",                  330,  50, 170, 26),
    (THEY_HEAR_PCT, Kind::Value,  "",                  502,  50,  42, 24),
    (LABEL,         Kind::Label,  "Trigger",            16,  90,  74, 24),
    (TRIGGER,       Kind::KeyBox, "",                   92,  90, 130, 24),
    (LABEL,         Kind::Label,  "Wait (ms)",         242,  90,  58, 24),
    (WAIT,          Kind::Number, "",                  302,  90,  60, 24),
    (LABEL,         Kind::Label,  "Delay (ms)",        382,  90,  62, 24),
    (DELAY,         Kind::Number, "",                  446,  90,  60, 24),
    (LIST,          Kind::List,   "",                   16, 128, 528, 190),
    (LABEL,         Kind::Label,  "Key",                16, 330,  30, 24),
    (KEY,           Kind::KeyBox, "",                   48, 330, 100, 24),
    (LABEL,         Kind::Label,  "Volume",            164, 330,  46, 24),
    (VOLUME,        Kind::Slider, "",                  210, 330, 130, 26),
    (VOLUME_PCT,    Kind::Value,  "",                  342, 330,  42, 24),
    (PREVIEW,       Kind::Button, "Preview",           390, 329,  74, 26),
    (REMOVE,        Kind::Button, "Remove",            470, 329,  74, 26),
    (ADD,           Kind::Button, "Add sounds...",      16, 370, 110, 28),
    (TICK,          Kind::Check,  "Tick on trigger",   150, 372, 120, 24),
    (AUTOSTART,     Kind::Check,  "Start with Windows",290, 372, 150, 24),
    (STATUS,        Kind::Label,  "",                   16, 412, 528, 24),
    (LABEL,         Kind::Label,  "Settings file",      16, 440,  74, 20),
    (SETTINGS_LINK, Kind::Link,   "",                   92, 440, 452, 20),
];

const COLUMNS: [(&str, i32); 4] = [("Sound", 200), ("Key", 70), ("Volume", 70), ("File", 162)];

struct App {
    hwnd: HWND,
    path: PathBuf,
    cfg: RefCell<Config>,
    /// Devices behind each entry of the two lists; the first is "automatic".
    devices: [RefCell<Vec<DeviceRef>>; 2],
    selected: Cell<Option<usize>>,
    /// Set while we change controls ourselves, so we ignore their notifications.
    updating: Cell<bool>,
    waiting: Cell<bool>,
    trigger_ok: Cell<bool>,
    playing: RefCell<Option<Arc<AtomicBool>>>,
    play_number: Cell<usize>,
    font: Cell<HFONT>,
    tray_icon: HICON,
    taskbar_created: u32,
}

fn send(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
}

fn set_text(hwnd: HWND, text: &str) {
    let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(text)) };
}

/// Fixed-size, null-terminated text for tray structures.
fn fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0; N];
    for (o, c) in out[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *o = c;
    }
    out
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v * dpi as i32 + 48) / 96
}

impl App {
    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(Some(self.hwnd), id) }.unwrap_or_default()
    }

    /// Runs `f` with control notifications ignored.
    fn quietly(&self, f: impl FnOnce()) {
        let before = self.updating.replace(true);
        f();
        self.updating.set(before);
    }

    // ---- building the window ----

    fn create_controls(&self) -> windows::core::Result<()> {
        for &(id, kind, text, ..) in LAYOUT {
            let tab = WS_TABSTOP.0;
            let (class, style, ex) = match kind {
                Kind::Label => (w!("STATIC"), 0x0200 | 0x4000 | 0x0080, 0), // centred vertically, ellipsis, no "&"
                Kind::Value => (w!("STATIC"), 0x0200 | 0x0002, 0),           // right-aligned
                Kind::Combo => (w!("COMBOBOX"), tab | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32, 0),
                Kind::Slider => (TRACKBAR_CLASSW, tab | TBS_NOTICKS, 0),
                Kind::KeyBox => (w!("EDIT"), tab | (ES_READONLY | ES_CENTER) as u32, WS_EX_CLIENTEDGE.0),
                Kind::Number => (w!("EDIT"), tab | (ES_NUMBER | ES_CENTER) as u32, WS_EX_CLIENTEDGE.0),
                Kind::List => (
                    w!("SysListView32"),
                    tab | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_EDITLABELS | LVS_NOSORTHEADER,
                    WS_EX_CLIENTEDGE.0,
                ),
                Kind::Button => (w!("BUTTON"), tab, 0),
                Kind::Check => (w!("BUTTON"), tab | BS_AUTOCHECKBOX as u32, 0),
                Kind::Link => (w!("BUTTON"), tab | BS_OWNERDRAW as u32, 0),
            };
            let control = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(ex),
                    class,
                    &HSTRING::from(text),
                    WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
                    0, 0, 0, 0,
                    Some(self.hwnd),
                    Some(HMENU(id as isize as *mut c_void)),
                    None,
                    None,
                )?
            };
            match kind {
                Kind::Slider => {
                    send(control, TBM_SETRANGE, 0, 100 << 16);
                    send(control, TBM_SETPAGESIZE, 0, 5);
                }
                Kind::Number => {
                    send(control, EM_SETLIMITTEXT, 5, 0);
                }
                Kind::KeyBox => unsafe {
                    let _ = SetWindowSubclass(control, Some(key_box_proc), 0, self as *const App as usize);
                },
                Kind::List => {
                    let full_row = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
                    send(control, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, full_row);
                    for (i, (name, _)) in COLUMNS.iter().enumerate() {
                        let mut name = wide(name);
                        let column = LVCOLUMNW { mask: LVCF_TEXT, pszText: PWSTR(name.as_mut_ptr()), ..Default::default() };
                        send(control, LVM_INSERTCOLUMNW, i, &column as *const _ as isize);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Positions everything for the current screen scaling.
    fn layout(&self, dpi: u32) {
        unsafe {
            let mut m = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
            let _ = SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, m.cbSize, Some(&mut m as *mut _ as *mut c_void), 0, dpi);
            let font = CreateFontIndirectW(&m.lfMessageFont);
            // Children were created in LAYOUT order.
            let mut child = GetWindow(self.hwnd, GW_CHILD).unwrap_or_default();
            for &(_, _, _, x, y, w, h) in LAYOUT {
                let s = |v| scale(v, dpi);
                let _ = SetWindowPos(child, None, s(x), s(y), s(w), s(h), SWP_NOZORDER | SWP_NOACTIVATE);
                send(child, WM_SETFONT, font.0 as usize, 1);
                child = GetWindow(child, GW_HWNDNEXT).unwrap_or_default();
            }
            for (i, (_, width)) in COLUMNS.iter().enumerate() {
                send(self.item(LIST), LVM_SETCOLUMNWIDTH, i, scale(*width, dpi) as isize);
            }
            let old = self.font.replace(font);
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
            for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
                if let Ok(icon) = load_icon(GetSystemMetricsForDpi(metric, dpi)) {
                    let old = send(self.hwnd, WM_SETICON, kind as usize, icon.0 as isize);
                    if old != 0 {
                        let _ = DestroyIcon(HICON(old as *mut c_void));
                    }
                }
            }
        }
    }

    // ---- showing the settings ----

    fn show_all(&self) {
        let c = self.cfg.borrow().clone();
        self.quietly(|| {
            send(self.item(I_HEAR), TBM_SETPOS, 1, c.i_hear as isize);
            send(self.item(THEY_HEAR), TBM_SETPOS, 1, c.they_hear as isize);
            set_text(self.item(I_HEAR_PCT), &format!("{}%", c.i_hear));
            set_text(self.item(THEY_HEAR_PCT), &format!("{}%", c.they_hear));
            set_text(self.item(TRIGGER), &c.trigger.display());
            set_text(self.item(WAIT), &c.wait_ms.to_string());
            set_text(self.item(DELAY), &c.delay_ms.to_string());
            send(self.item(TICK), BM_SETCHECK, c.tick as usize, 0);
            send(self.item(AUTOSTART), BM_SETCHECK, autostart_enabled() as usize, 0);
            set_text(self.item(SETTINGS_LINK), &self.path.display().to_string());
        });
        self.show_devices();
        self.show_sounds(if c.sounds.is_empty() { None } else { Some(0) });
    }

    fn show_devices(&self) {
        let found = player::list_devices().unwrap_or_default();
        let (phones, cable) = {
            let c = self.cfg.borrow();
            (c.headphones.clone(), c.cable.clone())
        };
        for (slot, id, auto, chosen) in
            [(0, PHONES, "Windows default output", phones), (1, CABLE, "VB-CABLE (automatic)", cable)]
        {
            let mut names = vec![auto.to_string()];
            let mut refs = vec![DeviceRef::default()];
            for d in &found {
                names.push(d.name.clone());
                refs.push(DeviceRef { id: d.id.clone(), name: d.name.clone() });
            }
            let selected = refs.iter().position(|r| r.id == chosen.id).or_else(|| refs.iter().position(|r| r.name == chosen.name));
            let selected = selected.unwrap_or_else(|| {
                names.push(format!("{} (not connected)", chosen.name));
                refs.push(chosen);
                refs.len() - 1
            });
            *self.devices[slot].borrow_mut() = refs;
            self.quietly(|| {
                let combo = self.item(id);
                send(combo, CB_RESETCONTENT, 0, 0);
                for n in &names {
                    send(combo, CB_ADDSTRING, 0, wide(n).as_ptr() as isize);
                }
                send(combo, CB_SETCURSEL, selected, 0);
            });
        }
    }

    fn set_cell(&self, row: usize, column: i32, text: &str) {
        let mut text = wide(text);
        let item = LVITEMW { iSubItem: column, pszText: PWSTR(text.as_mut_ptr()), ..Default::default() };
        send(self.item(LIST), LVM_SETITEMTEXTW, row, &item as *const _ as isize);
    }

    fn show_row(&self, row: usize) {
        let Some(s) = self.cfg.borrow().sounds.get(row).cloned() else { return };
        let path = Path::new(&s.file);
        let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        self.quietly(|| {
            self.set_cell(row, 0, &s.name);
            self.set_cell(row, 1, &s.key.map(keys::display_name).unwrap_or_else(|| "none".into()));
            self.set_cell(row, 2, &format!("{}%", s.volume));
            self.set_cell(row, 3, &if path.is_file() { file } else { format!("MISSING: {file}") });
        });
    }

    fn show_sounds(&self, select: Option<usize>) {
        let count = self.cfg.borrow().sounds.len();
        let list = self.item(LIST);
        self.quietly(|| {
            send(list, LVM_DELETEALLITEMS, 0, 0);
            for row in 0..count {
                let item = LVITEMW { iItem: row as i32, ..Default::default() };
                send(list, LVM_INSERTITEMW, 0, &item as *const _ as isize);
                self.show_row(row);
            }
            if let Some(row) = select {
                let state = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
                let item = LVITEMW { state, stateMask: state, ..Default::default() };
                send(list, LVM_SETITEMSTATE, row, &item as *const _ as isize);
                send(list, LVM_ENSUREVISIBLE, row, 0);
            }
        });
        self.selected.set(select);
        self.show_selected();
    }

    /// Shows the selected sound's key and volume below the list.
    fn show_selected(&self) {
        let sound = self.selected.get().and_then(|i| self.cfg.borrow().sounds.get(i).cloned());
        self.quietly(|| {
            for id in [KEY, VOLUME, PREVIEW, REMOVE] {
                let _ = unsafe { EnableWindow(self.item(id), sound.is_some()) };
            }
            let (key, volume, pct) = match &sound {
                Some(s) => (s.key.map(keys::display_name).unwrap_or_else(|| "none".into()), s.volume, format!("{}%", s.volume)),
                None => Default::default(),
            };
            set_text(self.item(KEY), &key);
            send(self.item(VOLUME), TBM_SETPOS, 1, volume as isize);
            set_text(self.item(VOLUME_PCT), &pct);
        });
    }

    fn status(&self, text: &str) {
        set_text(self.item(STATUS), text);
        self.tray(NIM_MODIFY, text, None);
    }

    /// Looks for setup problems and shows the first one, or that all is well.
    fn show_health(&self) {
        let text = self.problem().unwrap_or_else(|| {
            let c = self.cfg.borrow();
            let trigger = c.trigger.display();
            if c.sounds.is_empty() {
                "Add a sound to get started, or drop files onto this window.".into()
            } else if c.sounds.iter().all(|s| s.key.is_none()) {
                "Click the Key box and press a key to give your sound a key.".into()
            } else {
                format!("Ready. Press {trigger}, then a sound's key.")
            }
        });
        self.status(&text);
    }

    fn problem(&self) -> Option<String> {
        let (trigger, phones, cable) = {
            let c = self.cfg.borrow();
            (c.trigger.display(), c.headphones.clone(), c.cable.clone())
        };
        if !self.trigger_ok.get() {
            return Some(format!("Another program is using {trigger}. Choose a different trigger."));
        }
        let cable = match Target::Cable(cable).find() {
            Ok(d) => d,
            Err(e) => return Some(format!("Others can't hear you: {e}.")),
        };
        match Target::Headphones(phones).find() {
            Err(e) => Some(format!("You won't hear sounds: {e}.")),
            Ok(p) if p.id == cable.id => {
                Some("You and they are set to the same device. Check your Windows default output.".into())
            }
            Ok(_) => None,
        }
    }

    // ---- tray icon ----

    fn tray(&self, action: NOTIFY_ICON_MESSAGE, tip: &str, balloon: Option<&str>) {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.tray_icon,
            szTip: fixed(&format!("Hyperbouffonnerie: {tip}")),
            ..Default::default()
        };
        if let Some(text) = balloon {
            data.uFlags |= NIF_INFO;
            data.szInfo = fixed(text);
            data.szInfoTitle = fixed("Hyperbouffonnerie is still running");
            data.dwInfoFlags = NIIF_INFO;
        }
        let _ = unsafe { Shell_NotifyIconW(action, &data) };
    }

    fn tray_menu(&self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_STOP, w!("Stop sound"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Exit"));
            let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Needed so the menu closes when you click elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, self.hwnd, None);
            let _ = DestroyMenu(menu);
            match choice.0 as usize {
                MENU_OPEN => self.show_window(),
                MENU_STOP => {
                    self.stop_waiting();
                    self.stop_sound();
                    self.show_health();
                }
                MENU_EXIT => {
                    let _ = DestroyWindow(self.hwnd);
                }
                _ => {}
            }
        }
    }

    fn show_window(&self) {
        self.show_devices();
        self.show_health();
        unsafe {
            let how = if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW };
            let _ = ShowWindow(self.hwnd, how);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn hide_window(&self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        if !self.cfg.borrow().told_about_tray {
            self.cfg.borrow_mut().told_about_tray = true;
            let trigger = self.cfg.borrow().trigger.display();
            let text = format!("{trigger} keeps working. Click the tray icon to open the window, or right-click it to exit.");
            self.tray(NIM_MODIFY, "running", Some(&text));
        }
        self.save_now();
    }

    // ---- saving ----

    /// Saves shortly, so dragging a slider does not write the file repeatedly.
    fn changed(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_SAVE, 500, None) };
    }

    fn save_now(&self) {
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_SAVE) };
        let result = self.cfg.borrow().save(&self.path);
        if let Err(e) = result {
            self.status(&format!("Could not save settings: {e}"));
        }
    }

    /// Draws the settings button as a link. Windows' own link control can keep the wrong
    /// text size after moving between screens with different scaling.
    fn draw_link(&self, d: &DRAWITEMSTRUCT) {
        unsafe {
            let mut look = LOGFONTW::default();
            GetObjectW(self.font.get().into(), size_of::<LOGFONTW>() as i32, Some(&mut look as *mut _ as *mut c_void));
            look.lfUnderline = 1;
            let font = CreateFontIndirectW(&look);
            let before = SelectObject(d.hDC, font.into());
            let mut area = d.rcItem;
            FillRect(d.hDC, &area, GetSysColorBrush(COLOR_BTNFACE));
            SetBkMode(d.hDC, TRANSPARENT);
            SetTextColor(d.hDC, COLORREF(GetSysColor(COLOR_HOTLIGHT)));
            let mut text: Vec<u16> = self.path.display().to_string().encode_utf16().collect();
            let how = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_PATH_ELLIPSIS;
            DrawTextW(d.hDC, &mut text, &mut area, how);
            if d.itemState.0 & ODS_FOCUS.0 != 0 && d.itemState.0 & ODS_NOFOCUSRECT.0 == 0 {
                let _ = DrawFocusRect(d.hDC, &d.rcItem);
            }
            SelectObject(d.hDC, before);
            let _ = DeleteObject(font.into());
        }
    }

    /// Opens the settings folder with the file selected.
    fn open_settings_folder(&self) {
        self.save_now(); // the file may not exist yet
        let select = HSTRING::from(format!("/select,\"{}\"", self.path.display()));
        unsafe { ShellExecuteW(Some(self.hwnd), None, w!("explorer.exe"), &select, None, SW_SHOWNORMAL) };
    }

    // ---- trigger flow ----

    fn reserve_trigger(&self) {
        let trigger = self.cfg.borrow().trigger;
        keys::release(self.hwnd, 0);
        self.trigger_ok.set(keys::reserve(self.hwnd, 0, trigger));
    }

    fn stop_waiting(&self) -> bool {
        if !self.waiting.replace(false) {
            return false;
        }
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_WAIT) };
        let count = self.cfg.borrow().sounds.len();
        (1..=count).for_each(|group| keys::release(self.hwnd, group));
        true
    }

    fn stop_sound(&self) {
        if let Some(flag) = self.playing.borrow_mut().take() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn on_trigger(&self) {
        if self.stop_waiting() {
            self.status("Cancelled.");
            return;
        }
        self.stop_sound();
        let (binds, wait, tick, phones) = {
            let c = self.cfg.borrow();
            let binds: Vec<_> = c.sounds.iter().enumerate().filter_map(|(i, s)| Some((i + 1, s.key?))).collect();
            (binds, c.wait_ms, c.tick, (Target::Headphones(c.headphones.clone()), c.i_hear as f32 / 100.0))
        };
        if binds.is_empty() {
            self.show_health();
            return;
        }
        let taken: Vec<_> = binds
            .iter()
            .filter(|(group, vk)| !keys::reserve(self.hwnd, *group, Bind::key(*vk)))
            .map(|(_, vk)| keys::display_name(*vk))
            .collect();
        self.waiting.set(true);
        unsafe { SetTimer(Some(self.hwnd), TIMER_WAIT, wait.max(1), None) };
        if tick {
            std::thread::spawn(move || {
                let _ = player::play(&player::Sound::Tick, &[phones], Instant::now(), &AtomicBool::new(false));
            });
        }
        if taken.is_empty() {
            self.status("Waiting for a sound key...");
        } else {
            self.status(&format!("Waiting... ({} is in use by another program)", taken.join(", ")));
        }
    }

    fn on_hotkey(&self, group: usize) {
        if group == 0 {
            self.on_trigger();
        } else if self.stop_waiting() {
            self.play(group - 1, false);
        }
    }

    fn play(&self, row: usize, preview: bool) {
        self.stop_sound();
        let (sound, mut targets, delay) = {
            let c = self.cfg.borrow();
            let Some(s) = c.sounds.get(row).cloned() else { return };
            let gain = |master: u32| master as f32 * s.volume as f32 / 10_000.0;
            let targets = vec![
                (Target::Headphones(c.headphones.clone()), gain(c.i_hear)),
                (Target::Cable(c.cable.clone()), gain(c.they_hear)),
            ];
            (s, targets, if preview { 0 } else { c.delay_ms })
        };
        if preview {
            targets.truncate(1);
        }
        let flag = Arc::new(AtomicBool::new(false));
        *self.playing.borrow_mut() = Some(flag.clone());
        let number = self.play_number.get() + 1;
        self.play_number.set(number);
        let start = Instant::now() + Duration::from_millis(delay as u64);
        let hwnd = self.hwnd.0 as isize;
        let file = player::Sound::File(sound.file);
        std::thread::spawn(move || {
            let error = player::play(&file, &targets, start, &flag).err().map(|e| e.to_string());
            let error = error.map_or(0, |e| Box::into_raw(Box::new(e)) as isize);
            unsafe {
                let sent = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_APP_DONE, WPARAM(number), LPARAM(error));
                if sent.is_err() && error != 0 {
                    drop(Box::from_raw(error as *mut String));
                }
            }
        });
        self.status(&format!("{} {}", if preview { "Previewing" } else { "Playing" }, sound.name));
    }

    fn on_done(&self, number: usize, error: isize) {
        let error = (error != 0).then(|| unsafe { *Box::from_raw(error as *mut String) });
        if number != self.play_number.get() {
            return; // an older sound that has already been replaced
        }
        self.playing.borrow_mut().take();
        match error {
            Some(e) => self.status(&format!("Could not play: {e}")),
            None if !self.waiting.get() => self.show_health(),
            None => {}
        }
    }

    // ---- editing ----

    fn key_captured(&self, id: i32, vk: u32, mods: u32) {
        let row = self.selected.get();
        let clash = {
            let c = self.cfg.borrow();
            let other = c.sounds.iter().enumerate().find(|(i, s)| s.key == Some(vk) && (id == TRIGGER || Some(*i) != row));
            match other {
                Some((_, s)) => Some(format!("{} is already used by \"{}\".", keys::display_name(vk), s.name)),
                None if id == KEY && c.trigger.vk == vk => Some(format!("{} is the trigger.", keys::display_name(vk))),
                None => None,
            }
        };
        if let Some(text) = clash {
            self.status(&text);
            return;
        }
        if id == TRIGGER {
            self.cfg.borrow_mut().trigger = Bind { vk, mods };
        } else if let Some(row) = row {
            if let Some(s) = self.cfg.borrow_mut().sounds.get_mut(row) {
                s.key = Some(vk);
            }
            self.show_row(row);
        }
        self.changed();
        // Leaving the box puts the trigger back in force and refreshes the text.
        let _ = unsafe { SetFocus(Some(self.item(LIST))) };
        if id == KEY && matches!(vk, 0x57 | 0x41 | 0x53 | 0x44) {
            let k = keys::display_name(vk);
            self.status(&format!("Careful: {k} is a movement key in many games. Pressing it after the trigger plays this sound."));
        }
    }

    fn clear_key(&self) {
        let Some(row) = self.selected.get() else { return };
        if let Some(s) = self.cfg.borrow_mut().sounds.get_mut(row) {
            s.key = None;
        }
        self.show_row(row);
        self.changed();
        let _ = unsafe { SetFocus(Some(self.item(LIST))) };
    }

    fn add_files(&self, files: Vec<PathBuf>) {
        let is_audio = |p: &PathBuf| {
            p.extension().is_some_and(|e| AUDIO_FILES.iter().any(|a| e.eq_ignore_ascii_case(a)))
        };
        let (good, bad): (Vec<_>, Vec<_>) = files.into_iter().partition(is_audio);
        if !good.is_empty() {
            self.stop_waiting();
            let last = {
                let mut c = self.cfg.borrow_mut();
                c.sounds.extend(good.iter().map(|p| Sound {
                    name: p.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                    file: p.to_string_lossy().into_owned(),
                    key: None,
                    volume: 100,
                }));
                c.sounds.len() - 1
            };
            self.show_sounds(Some(last));
            self.changed();
            self.show_health();
        }
        if let Some(p) = bad.first() {
            self.status(&format!("Not a supported sound file: {}", p.file_name().unwrap_or_default().to_string_lossy()));
        }
    }

    fn pick_files(&self) -> windows::core::Result<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
            let pattern = HSTRING::from(AUDIO_FILES.map(|e| format!("*.{e}")).join(";"));
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Sound files"), pszSpec: PCWSTR(pattern.as_ptr()) }])?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            dialog.Show(Some(self.hwnd))?;
            let items = dialog.GetResults()?;
            let mut files = Vec::new();
            for i in 0..items.GetCount()? {
                let raw = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                files.push(PathBuf::from(raw.to_string().unwrap_or_default()));
                CoTaskMemFree(Some(raw.0 as *const c_void));
            }
            Ok(files)
        }
    }

    fn remove_selected(&self) {
        let Some(row) = self.selected.get() else { return };
        self.stop_waiting();
        let left = {
            let mut c = self.cfg.borrow_mut();
            if row < c.sounds.len() {
                c.sounds.remove(row);
            }
            c.sounds.len()
        };
        self.show_sounds((left > 0).then(|| row.min(left.saturating_sub(1))));
        self.changed();
        self.show_health();
    }

    fn on_command(&self, id: i32, code: u32) {
        if self.updating.get() {
            return;
        }
        match (id, code) {
            (PHONES | CABLE, CBN_DROPDOWN) => self.show_devices(),
            (PHONES | CABLE, CBN_SELCHANGE) => {
                let at = send(self.item(id), CB_GETCURSEL, 0, 0) as usize;
                let slot = (id == CABLE) as usize;
                let Some(device) = self.devices[slot].borrow().get(at).cloned() else { return };
                {
                    let mut c = self.cfg.borrow_mut();
                    *(if id == PHONES { &mut c.headphones } else { &mut c.cable }) = device;
                }
                self.changed();
                self.show_health();
            }
            (WAIT | DELAY, EN_CHANGE) => {
                let mut text = [0u16; 8];
                let n = unsafe { GetWindowTextW(self.item(id), &mut text) } as usize;
                if let Ok(ms) = String::from_utf16_lossy(&text[..n]).parse::<u32>() {
                    let mut c = self.cfg.borrow_mut();
                    *(if id == WAIT { &mut c.wait_ms } else { &mut c.delay_ms }) = ms.min(MAX_MS);
                    drop(c);
                    self.changed();
                }
            }
            (WAIT | DELAY, EN_KILLFOCUS) => {
                // Shows the value really in use, for example after leaving the box empty.
                let ms = { let c = self.cfg.borrow(); if id == WAIT { c.wait_ms } else { c.delay_ms } };
                self.quietly(|| set_text(self.item(id), &ms.to_string()));
            }
            (TICK, BN_CLICKED) => {
                let on = send(self.item(TICK), BM_GETCHECK, 0, 0) == 1;
                self.cfg.borrow_mut().tick = on;
                self.changed();
            }
            (AUTOSTART, BN_CLICKED) => {
                set_autostart(send(self.item(AUTOSTART), BM_GETCHECK, 0, 0) == 1);
                send(self.item(AUTOSTART), BM_SETCHECK, autostart_enabled() as usize, 0);
            }
            (PREVIEW, BN_CLICKED) => {
                if let Some(row) = self.selected.get() {
                    self.play(row, true);
                }
            }
            (SETTINGS_LINK, BN_CLICKED) => self.open_settings_folder(),
            (REMOVE, BN_CLICKED) => self.remove_selected(),
            (ADD, BN_CLICKED) => {
                // Cancelling the dialog is reported as an error; there is nothing to add then.
                self.add_files(self.pick_files().unwrap_or_default());
            }
            _ => {}
        }
    }

    fn on_slider(&self, control: HWND) {
        let id = unsafe { GetDlgCtrlID(control) };
        let value = send(control, TBM_GETPOS, 0, 0).clamp(0, 100) as u32;
        let label = match id {
            I_HEAR => {
                self.cfg.borrow_mut().i_hear = value;
                I_HEAR_PCT
            }
            THEY_HEAR => {
                self.cfg.borrow_mut().they_hear = value;
                THEY_HEAR_PCT
            }
            VOLUME => {
                let Some(row) = self.selected.get() else { return };
                if let Some(s) = self.cfg.borrow_mut().sounds.get_mut(row) {
                    s.volume = value;
                }
                self.quietly(|| self.set_cell(row, 2, &format!("{value}%")));
                VOLUME_PCT
            }
            _ => return,
        };
        set_text(self.item(label), &format!("{value}%"));
        self.changed();
    }

    fn on_notify(&self, header: &NMHDR) -> isize {
        if header.idFrom != LIST as usize {
            return 0;
        }
        match header.code {
            LVN_ITEMCHANGED if !self.updating.get() => {
                let row = send(self.item(LIST), LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                let row = usize::try_from(row).ok();
                if row != self.selected.replace(row) {
                    self.show_selected();
                }
            }
            LVN_ENDLABELEDITW => {
                let info = unsafe { &*(header as *const NMHDR as *const NMLVDISPINFOW) };
                if info.item.pszText.is_null() {
                    return 0; // cancelled
                }
                let name = unsafe { info.item.pszText.to_string() }.unwrap_or_default();
                let name = name.trim();
                if name.is_empty() {
                    return 0;
                }
                if let Some(s) = self.cfg.borrow_mut().sounds.get_mut(info.item.iItem as usize) {
                    s.name = name.into();
                }
                self.changed();
                return 1;
            }
            _ => {}
        }
        0
    }

    fn handle(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
        match msg {
            WM_HOTKEY => self.on_hotkey(keys::group_of(w.0)),
            WM_TIMER if w.0 == TIMER_WAIT => {
                if self.stop_waiting() {
                    self.show_health();
                }
            }
            WM_TIMER if w.0 == TIMER_SAVE => self.save_now(),
            WM_APP_DONE => self.on_done(w.0, l.0),
            WM_APP_SHOW => self.show_window(),
            WM_APP_TRAY => match l.0 as u32 {
                WM_LBUTTONUP => self.show_window(),
                WM_RBUTTONUP => self.tray_menu(),
                _ => {}
            },
            WM_COMMAND => self.on_command((w.0 & 0xFFFF) as i16 as i32, (w.0 >> 16) as u32 & 0xFFFF),
            WM_HSCROLL => self.on_slider(HWND(l.0 as *mut c_void)),
            WM_NOTIFY => return Some(self.on_notify(unsafe { &*(l.0 as *const NMHDR) })),
            WM_DRAWITEM if w.0 == SETTINGS_LINK as usize => {
                self.draw_link(unsafe { &*(l.0 as *const DRAWITEMSTRUCT) });
                return Some(1);
            }
            WM_SETCURSOR if w.0 == self.item(SETTINGS_LINK).0 as usize => {
                unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
                return Some(1);
            }
            WM_DROPFILES => {
                let drop = HDROP(w.0 as *mut c_void);
                let mut files = Vec::new();
                unsafe {
                    for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                        let mut buffer = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                        let n = DragQueryFileW(drop, i, Some(&mut buffer)) as usize;
                        files.push(PathBuf::from(String::from_utf16_lossy(&buffer[..n])));
                    }
                    DragFinish(drop);
                }
                self.add_files(files);
            }
            WM_SETFOCUS => {
                let _ = unsafe { SetFocus(Some(self.item(LIST))) };
            }
            WM_CTLCOLORSTATIC => {
                // Key boxes are read-only, which Windows would draw as greyed out.
                let control = HWND(l.0 as *mut c_void);
                let id = unsafe { GetDlgCtrlID(control) };
                let enabled = unsafe { IsWindowEnabled(control) }.as_bool();
                if !matches!(id, KEY | TRIGGER) || !enabled {
                    return None;
                }
                unsafe {
                    SetBkColor(HDC(w.0 as *mut c_void), COLORREF(GetSysColor(COLOR_WINDOW)));
                    return Some(GetSysColorBrush(COLOR_WINDOW).0 as isize);
                }
            }
            WM_DPICHANGED => {
                self.layout((w.0 & 0xFFFF) as u32);
                let r = unsafe { &*(l.0 as *const RECT) };
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = unsafe { SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags) };
            }
            WM_CLOSE => self.hide_window(),
            WM_ENDSESSION if w.0 != 0 => self.save_now(),
            WM_DESTROY => {
                self.stop_waiting();
                keys::release(self.hwnd, 0);
                self.stop_sound();
                self.save_now();
                self.tray(NIM_DELETE, "", None);
                unsafe { PostQuitMessage(0) };
            }
            // Explorer restarted, so the tray icon has to be added again.
            m if m == self.taskbar_created => {
                self.tray(NIM_ADD, "running", None);
                self.show_health();
            }
            _ => return None,
        }
        Some(0)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App;
        if let Some(result) = app.as_ref().and_then(|app| app.handle(msg, w, l)) {
            return LRESULT(result);
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

/// A box that shows a key and, while focused, takes the next key you press.
unsafe extern "system" fn key_box_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, data: usize) -> LRESULT {
    let app = unsafe { &*(data as *const App) };
    let id = unsafe { GetDlgCtrlID(hwnd) };
    let vk = w.0 as u32;
    match msg {
        WM_GETDLGCODE => {
            let tab = l.0 != 0 && unsafe { (*(l.0 as *const MSG)).wParam.0 } == VK_TAB.0 as usize;
            return LRESULT(if tab { 0 } else { DLGC_WANTALLKEYS as isize });
        }
        WM_SETFOCUS => {
            app.stop_waiting();
            // Otherwise pressing the current trigger would not reach this box.
            keys::release(app.hwnd, 0);
            set_text(hwnd, "press a key");
            app.status(if id == KEY { "Press a key. Delete removes it, Esc cancels." } else { "Press a key, or a combination such as Ctrl+Alt+P. Esc cancels." });
        }
        WM_KILLFOCUS => {
            app.reserve_trigger();
            set_text(app.item(TRIGGER), &app.cfg.borrow().trigger.display());
            app.show_selected();
            app.show_health();
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            match VIRTUAL_KEY(vk as u16) {
                VK_TAB => return unsafe { DefSubclassProc(hwnd, msg, w, l) },
                VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN | VK_CAPITAL => {}
                VK_ESCAPE => {
                    let _ = unsafe { SetFocus(Some(app.item(LIST))) };
                }
                VK_DELETE | VK_BACK if id == KEY => app.clear_key(),
                _ if keys::is_bindable(vk) => {
                    let held = |k: VIRTUAL_KEY, bit: u32| if unsafe { GetKeyState(k.0 as i32) } < 0 { bit } else { 0 };
                    let mods = if id == TRIGGER { held(VK_MENU, 1) | held(VK_CONTROL, 2) | held(VK_SHIFT, 4) } else { 0 };
                    app.key_captured(id, vk, mods);
                }
                _ => app.status("That key can't be used. Try another one."),
            }
            return LRESULT(0);
        }
        WM_CHAR | WM_SYSCHAR | WM_CONTEXTMENU => return LRESULT(0),
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

// ---- start with Windows ----

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: PCWSTR = w!("Hyperbouffonnerie");
/// The program was called buffON before.
const OLD_RUN_NAME: PCWSTR = w!("buffON");

fn autostart_enabled() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

/// Moves a "Start with Windows" entry made under the old name to this program.
fn adopt_old_autostart() {
    if unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, OLD_RUN_NAME) } == ERROR_SUCCESS {
        set_autostart(true);
    }
}

fn set_autostart(on: bool) {
    unsafe {
        if !on {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
        } else if let Ok(exe) = std::env::current_exe() {
            let command = wide(&format!("\"{}\" --tray", exe.display()));
            let bytes = (command.len() * 2) as u32;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(command.as_ptr() as *const c_void), bytes);
        }
    }
}

/// The app's icon at a size in pixels.
fn load_icon(size: i32) -> windows::core::Result<HICON> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        LoadImageW(Some(instance), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR).map(|h| HICON(h.0))
    }
}

pub fn run(cfg: Config, path: PathBuf, start_hidden: bool) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let (large, small) = (load_icon(GetSystemMetrics(SM_CXICON))?, load_icon(GetSystemMetrics(SM_CXSMICON))?);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: large,
            hIconSm: small,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);

        let at = CW_USEDEFAULT;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), CLASS, w!("Hyperbouffonnerie"), WINDOW_STYLE_, at, at, 100, 100, None, None, Some(instance), None,
        )?;
        // Lives as long as the program.
        let app: &'static App = Box::leak(Box::new(App {
            hwnd,
            path,
            cfg: RefCell::new(cfg),
            devices: Default::default(),
            selected: Cell::new(None),
            updating: Cell::new(false),
            waiting: Cell::new(false),
            trigger_ok: Cell::new(false),
            playing: RefCell::new(None),
            play_number: Cell::new(0),
            font: Cell::new(HFONT::default()),
            tray_icon: small,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        }));
        app.create_controls()?;
        let dpi = GetDpiForWindow(hwnd);
        app.layout(dpi);
        let mut r = RECT { left: 0, top: 0, right: scale(CLIENT.0, dpi), bottom: scale(CLIENT.1, dpi) };
        AdjustWindowRectExForDpi(&mut r, WINDOW_STYLE_, false, WINDOW_EX_STYLE(0), dpi)?;
        SetWindowPos(hwnd, None, 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as *const App as isize);
        DragAcceptFiles(hwnd, true);

        adopt_old_autostart();
        app.reserve_trigger();
        app.tray(NIM_ADD, "running", None);
        app.show_all();
        app.show_health();
        if !start_hidden {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}
