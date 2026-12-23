//! Settings, stored as a small text file in %APPDATA%\Hyperbouffonnerie.

use std::path::{Path, PathBuf};

use crate::keys::Bind;

/// An output device. Empty means "choose automatically".
#[derive(Clone, Default, PartialEq, Debug)]
pub struct DeviceRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Sound {
    pub name: String,
    pub file: String,
    pub key: Option<u32>,
    pub volume: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Config {
    pub trigger: Bind,
    pub wait_ms: u32,
    pub delay_ms: u32,
    pub tick: bool,
    pub headphones: DeviceRef,
    pub cable: DeviceRef,
    pub i_hear: u32,
    pub they_hear: u32,
    pub told_about_tray: bool,
    pub sounds: Vec<Sound>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            trigger: Bind::key(0x77), // F8
            wait_ms: 3000,
            delay_ms: 500,
            tick: true,
            headphones: DeviceRef::default(),
            cable: DeviceRef::default(),
            i_hear: 40,
            they_hear: 60,
            told_about_tray: false,
            sounds: Vec::new(),
        }
    }
}

pub const MAX_MS: u32 = 60_000;

pub fn path() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Hyperbouffonnerie").join("config.ini")
}

/// The program was called buffON before; carries its settings over the first time.
pub fn adopt_old_settings(new: &Path) {
    let Some(old) = new.ancestors().nth(2).map(|d| d.join("buffON").join("config.ini")) else { return };
    if new.exists() || !old.is_file() {
        return;
    }
    if let Some(dir) = new.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::copy(old, new);
}

impl Config {
    /// Unknown or invalid lines are skipped, so a hand-editing slip loses one setting, not all.
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.eq_ignore_ascii_case("[sound]") {
                c.sounds.push(Sound { name: String::new(), file: String::new(), key: None, volume: 100 });
                continue;
            }
            let Some((name, value)) = line.split_once('=') else { continue };
            let (name, value) = (name.trim(), value.trim());
            let number = |max: u32| value.parse::<u32>().ok().map(|n| n.min(max));
            if let Some(s) = c.sounds.last_mut() {
                match name {
                    "name" => s.name = value.into(),
                    "file" => s.file = value.into(),
                    "key" => s.key = Bind::parse(value).map(|b| b.vk),
                    "volume" => s.volume = number(100).unwrap_or(s.volume),
                    _ => {}
                }
                continue;
            }
            match name {
                "trigger" => c.trigger = Bind::parse(value).unwrap_or(c.trigger),
                "wait_ms" => c.wait_ms = number(MAX_MS).unwrap_or(c.wait_ms),
                "delay_ms" => c.delay_ms = number(MAX_MS).unwrap_or(c.delay_ms),
                "tick" => c.tick = value == "on",
                "i_hear" => c.i_hear = number(100).unwrap_or(c.i_hear),
                "they_hear" => c.they_hear = number(100).unwrap_or(c.they_hear),
                "headphones_id" => c.headphones.id = value.into(),
                "headphones_name" => c.headphones.name = value.into(),
                "cable_id" => c.cable.id = value.into(),
                "cable_name" => c.cable.name = value.into(),
                "told_about_tray" => c.told_about_tray = value == "on",
                _ => {}
            }
        }
        c.sounds.retain(|s| !s.file.is_empty());
        // One key can only play one sound.
        let mut used = vec![c.trigger.vk];
        for s in &mut c.sounds {
            match s.key {
                Some(k) if used.contains(&k) => s.key = None,
                Some(k) => used.push(k),
                None => {}
            }
        }
        c
    }

    pub fn to_text(&self) -> String {
        let on = |b: bool| if b { "on" } else { "off" };
        let mut t = format!(
            "# Hyperbouffonnerie settings. Close Hyperbouffonnerie before editing this file.\n\n\
             trigger = {}\nwait_ms = {}\ndelay_ms = {}\ntick = {}\n\
             headphones_id = {}\nheadphones_name = {}\ncable_id = {}\ncable_name = {}\n\
             i_hear = {}\nthey_hear = {}\ntold_about_tray = {}\n",
            self.trigger.to_file(), self.wait_ms, self.delay_ms, on(self.tick),
            self.headphones.id, self.headphones.name, self.cable.id, self.cable.name,
            self.i_hear, self.they_hear, on(self.told_about_tray),
        );
        for s in &self.sounds {
            let key = s.key.map(|k| Bind::key(k).to_file()).unwrap_or_default();
            t += &format!("\n[sound]\nname = {}\nfile = {}\nkey = {key}\nvolume = {}\n", s.name, s.file, s.volume);
        }
        t
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Ok(Self::parse(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Cannot read {}: {e}", path.display())),
        }
    }

    /// Writes a temporary file first, so a crash cannot leave half a settings file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, self.to_text())?;
        std::fs::rename(temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Config {
        let sound = |name: &str, key| Sound { name: name.into(), file: format!(r"C:\é=x\{name}.mp3"), key, volume: 55 };
        Config {
            trigger: Bind { vk: 0x50, mods: 3 },
            wait_ms: 1234,
            tick: false,
            cable: DeviceRef { id: "{0.0}.{abc}".into(), name: "CABLE Input (VB)".into() },
            sounds: vec![sound("airhorn = loud", Some(0x48)), sound("no key", None)],
            ..Config::default()
        }
    }

    #[test]
    fn round_trips() {
        assert_eq!(Config::parse(&sample().to_text()), sample());
        assert_eq!(Config::parse(""), Config::default());
    }

    #[test]
    fn tolerates_bad_lines_and_duplicate_keys() {
        let c = Config::parse(
            "trigger = F12\nwait_ms = 99999999\ndelay_ms = x\nnonsense\n\
             [sound]\nfile = a.mp3\nkey = H\n[sound]\nfile = b.mp3\nkey = H\n\
             [sound]\nfile = c.mp3\nkey = F8\n[sound]\nname = no file\n",
        );
        assert_eq!((c.trigger, c.wait_ms, c.delay_ms), (Bind::key(0x77), MAX_MS, 500));
        assert_eq!(c.sounds.iter().map(|s| s.key).collect::<Vec<_>>(), [Some(0x48), None, None]);
    }

    #[test]
    fn adopts_old_settings_once() {
        let dir = std::env::temp_dir().join(format!("hyperbouffonnerie-adopt-{}", std::process::id()));
        let (old, new) = (dir.join("buffON").join("config.ini"), dir.join("Hyperbouffonnerie").join("config.ini"));
        adopt_old_settings(&new);
        assert!(!new.exists());
        sample().save(&old).unwrap();
        adopt_old_settings(&new);
        assert_eq!(Config::load(&new), Ok(sample()));
        Config::default().save(&new).unwrap();
        adopt_old_settings(&new);
        assert_eq!(Config::load(&new), Ok(Config::default()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_and_replaces() {
        let dir = std::env::temp_dir().join(format!("hyperbouffonnerie-test-{}", std::process::id()));
        let file = dir.join("config.ini");
        assert_eq!(Config::load(&file), Ok(Config::default()));
        Config::default().save(&file).unwrap();
        sample().save(&file).unwrap();
        assert_eq!(Config::load(&file), Ok(sample()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
