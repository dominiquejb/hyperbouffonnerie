//! Key names, and reserving keys with Windows.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// A key plus the modifiers that must be held (bits as in `HOT_KEY_MODIFIERS`:
/// 1 = Alt, 2 = Ctrl, 4 = Shift).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bind {
    pub vk: u32,
    pub mods: u32,
}

const MODS: [(u32, &str); 3] = [(2, "Ctrl"), (1, "Alt"), (4, "Shift")];
const NAMED: [(u32, &str); 16] = [
    (0x13, "Pause"), (0x20, "Space"), (0x21, "PageUp"), (0x22, "PageDown"),
    (0x23, "End"), (0x24, "Home"), (0x25, "Left"), (0x26, "Up"),
    (0x27, "Right"), (0x28, "Down"), (0x2D, "Insert"), (0x6A, "Num*"),
    (0x6B, "Num+"), (0x6D, "Num-"), (0x6E, "Num."), (0x6F, "Num/"),
];

/// Punctuation keys, whose codes differ between keyboard layouts.
fn is_punctuation(vk: u32) -> bool {
    matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

/// Keys that can be used as binds. F12 is reserved by Windows.
pub fn is_bindable(vk: u32) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69 | 0x70..=0x7A | 0x7C..=0x87)
        || is_punctuation(vk)
        || NAMED.iter().any(|n| n.0 == vk)
}

/// Name used in the settings file.
fn file_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => match NAMED.iter().find(|n| n.0 == vk) {
            Some(n) => n.1.into(),
            None => format!("VK{vk}"),
        },
    }
}

/// Name shown in the window, matching the user's keyboard layout.
pub fn display_name(vk: u32) -> String {
    if is_punctuation(vk) {
        let c = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0xFFFF;
        if let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) {
            return c.to_string();
        }
    }
    file_name(vk)
}

fn parse_vk(name: &str) -> Option<u32> {
    (1..=254u32).filter(|vk| is_bindable(*vk)).find(|vk| file_name(*vk).eq_ignore_ascii_case(name))
}

impl Bind {
    pub fn key(vk: u32) -> Self {
        Self { vk, mods: 0 }
    }

    fn format(self, key: String) -> String {
        let mut s = String::new();
        for (bit, name) in MODS {
            if self.mods & bit != 0 {
                s += name;
                s += "+";
            }
        }
        s + &key
    }

    pub fn to_file(self) -> String {
        self.format(file_name(self.vk))
    }

    pub fn display(self) -> String {
        self.format(display_name(self.vk))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (mut rest, mut mods) = (text.trim(), 0);
        while let Some((bit, tail)) = MODS.iter().find_map(|(bit, name)| {
            let head = rest.get(..name.len())?;
            let tail = rest[name.len()..].strip_prefix('+')?;
            head.eq_ignore_ascii_case(name).then_some((*bit, tail))
        }) {
            mods |= bit;
            rest = tail;
        }
        parse_vk(rest).map(|vk| Self { vk, mods })
    }
}

const COMBINATIONS: u32 = 8;

/// Which group a hotkey id belongs to.
pub fn group_of(id: usize) -> usize {
    id / COMBINATIONS as usize
}

/// Reserves a key with its modifiers plus any extra ones, so that it still works
/// while Ctrl, Alt or Shift is held in a game. False if another program has it.
pub fn reserve(hwnd: HWND, group: usize, bind: Bind) -> bool {
    let mut any = false;
    for m in (0..COMBINATIONS).filter(|m| m & bind.mods == bind.mods) {
        let id = group as i32 * COMBINATIONS as i32 + m as i32;
        any |= unsafe { RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(m) | MOD_NOREPEAT, bind.vk) }.is_ok();
    }
    any
}

pub fn release(hwnd: HWND, group: usize) {
    for m in 0..COMBINATIONS as i32 {
        let _ = unsafe { UnregisterHotKey(Some(hwnd), group as i32 * COMBINATIONS as i32 + m) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bindable_key_round_trips() {
        for vk in (1..=254).filter(|vk| is_bindable(*vk)) {
            for mods in 0..8 {
                let b = Bind { vk, mods };
                assert_eq!(Bind::parse(&b.to_file()), Some(b), "{}", b.to_file());
            }
        }
    }

    #[test]
    fn rejects_unusable_keys() {
        for name in ["", "F12", "F25", "Ctrl", "Ctrl+", "Shift+Alt", "Esc", "é"] {
            assert_eq!(Bind::parse(name), None, "{name}");
        }
        assert_eq!(Bind::parse("ctrl+alt+p"), Some(Bind { vk: 0x50, mods: 3 }));
    }
}
