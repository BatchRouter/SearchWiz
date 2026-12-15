use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_DELETE, VK_DOWN, VK_END, VK_F1, VK_F24, VK_HOME, VK_INSERT,
    VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SPACE, VK_UP,
};

const MODIFIERS: [(u32, &str); 3] = [
    (MOD_CONTROL, "Ctrl"),
    (MOD_ALT, "Alt"),
    (MOD_SHIFT, "Shift"),
];
const SPECIAL_KEYS: [(u16, &str); 11] = [
    (VK_SPACE, "Space"),
    (VK_INSERT, "Insert"),
    (VK_DELETE, "Delete"),
    (VK_HOME, "Home"),
    (VK_END, "End"),
    (VK_PRIOR, "Page Up"),
    (VK_NEXT, "Page Down"),
    (VK_UP, "Up"),
    (VK_DOWN, "Down"),
    (VK_LEFT, "Left"),
    (VK_RIGHT, "Right"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Shortcut {
    pub(super) modifiers: u32,
    pub(super) key: u32,
}

impl Shortcut {
    pub(super) const DEFAULT: Self = Self {
        modifiers: MOD_CONTROL | MOD_SHIFT,
        key: b'K' as u32,
    };

    /// Convert a recorded key combination. Returns `None` for keys a global
    /// shortcut cannot use or a combination without Ctrl or Alt.
    pub(super) fn from_recording(recorded: &eframe::egui::KeyboardShortcut) -> Option<Self> {
        use eframe::egui::Key;
        let key = recorded.logical_key;
        let code = match key {
            Key::Space => VK_SPACE,
            Key::Insert => VK_INSERT,
            Key::Delete => VK_DELETE,
            Key::Home => VK_HOME,
            Key::End => VK_END,
            Key::PageUp => VK_PRIOR,
            Key::PageDown => VK_NEXT,
            Key::ArrowUp => VK_UP,
            Key::ArrowDown => VK_DOWN,
            Key::ArrowLeft => VK_LEFT,
            Key::ArrowRight => VK_RIGHT,
            _ => {
                let name = key.name();
                match name.as_bytes() {
                    [letter @ b'A'..=b'Z'] => u16::from(*letter),
                    [digit @ b'0'..=b'9'] => u16::from(*digit),
                    [b'F', ..] => {
                        VK_F1.checked_add(name[1..].parse::<u16>().ok()?.checked_sub(1)?)?
                    }
                    _ => return None,
                }
            }
        };
        let modifiers = recorded.modifiers;
        let mut flags = 0;
        if modifiers.ctrl {
            flags |= MOD_CONTROL;
        }
        if modifiers.alt {
            flags |= MOD_ALT;
        }
        if modifiers.shift {
            flags |= MOD_SHIFT;
        }
        let shortcut = Self {
            modifiers: flags,
            key: code.into(),
        };
        shortcut.valid().then_some(shortcut)
    }

    fn valid(self) -> bool {
        self.modifiers & (MOD_CONTROL | MOD_ALT) != 0
            && self.modifiers & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT) == 0
            && self.key_name().is_some()
    }

    fn key_name(self) -> Option<String> {
        let key = u16::try_from(self.key).ok()?;
        Some(match key {
            VK_F1..=VK_F24 => format!("F{}", key - VK_F1 + 1),
            0x30..=0x39 | 0x41..=0x5a => char::from_u32(self.key)?.to_string(),
            _ => SPECIAL_KEYS.iter().find(|(code, _)| key == *code)?.1.into(),
        })
    }

    pub(super) fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::DEFAULT),
            Err(error) => return Err(error),
        };
        let shortcut: Self = serde_json::from_slice(&bytes)?;
        if !shortcut.valid() {
            return Err(io::Error::other("The saved key combination is invalid."));
        }
        Ok(shortcut)
    }

    pub(super) fn save(self, path: &Path) -> io::Result<()> {
        let directory = path.parent().expect("shortcut settings have a parent");
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &self)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, name) in MODIFIERS {
            if self.modifiers & flag != 0 {
                write!(out, "{name}+")?;
            }
        }
        out.write_str(&self.key_name().ok_or(fmt::Error)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Key, KeyboardShortcut, Modifiers};

    #[test]
    fn recorded_combinations_map_to_virtual_keys() {
        let record =
            |modifiers, key| Shortcut::from_recording(&KeyboardShortcut::new(modifiers, key));
        assert_eq!(
            record(Modifiers::CTRL | Modifiers::SHIFT, Key::K),
            Some(Shortcut::DEFAULT)
        );
        let alt_f5 = record(Modifiers::ALT, Key::F5).unwrap();
        assert_eq!(alt_f5.to_string(), "Alt+F5");
        assert_eq!(
            record(Modifiers::CTRL | Modifiers::ALT, Key::Num7)
                .unwrap()
                .to_string(),
            "Ctrl+Alt+7"
        );
        assert_eq!(
            record(Modifiers::CTRL, Key::PageDown).unwrap().to_string(),
            "Ctrl+Page Down"
        );
        assert_eq!(record(Modifiers::SHIFT, Key::K), None);
        assert_eq!(record(Modifiers::CTRL, Key::Escape), None);
    }
}
