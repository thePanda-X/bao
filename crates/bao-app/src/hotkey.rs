use std::fmt;
use std::str::FromStr;

/// The keys that apply a suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: HotkeyKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyKey {
    Space,
    Tab,
    /// F1 to F12.
    Function(u8),
    /// A capital letter or a digit.
    Character(char),
}

impl Default for Hotkey {
    fn default() -> Self {
        Self { control: true, alt: false, shift: false, key: HotkeyKey::Space }
    }
}

impl FromStr for Hotkey {
    type Err = ();

    /// Reads "Ctrl+Space", "alt + f", "F8" and the like.
    fn from_str(text: &str) -> Result<Self, ()> {
        let mut parts: Vec<String> = text.split('+').map(|part| part.trim().to_uppercase()).collect();
        let key = parts.pop().ok_or(())?;
        let key = match key.as_str() {
            "SPACE" => HotkeyKey::Space,
            "TAB" => HotkeyKey::Tab,
            _ => match (key.strip_prefix('F').and_then(|n| n.parse().ok()), key.as_bytes()) {
                (Some(number @ 1..=12), _) => HotkeyKey::Function(number),
                (_, [c]) if c.is_ascii_alphanumeric() => HotkeyKey::Character(char::from(*c)),
                _ => return Err(()),
            },
        };
        let mut hotkey = Self { control: false, alt: false, shift: false, key };
        for part in parts {
            match part.as_str() {
                "CTRL" | "CONTROL" => hotkey.control = true,
                "ALT" | "OPTION" => hotkey.alt = true,
                "SHIFT" => hotkey.shift = true,
                _ => return Err(()),
            }
        }
        // Alone, these keys type text.
        let types_text = matches!(key, HotkeyKey::Space | HotkeyKey::Character(_));
        if types_text && !hotkey.control && !hotkey.alt { Err(()) } else { Ok(hotkey) }
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (is_held, name) in [(self.control, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if is_held {
                f.write_str(name)?;
            }
        }
        match self.key {
            HotkeyKey::Space => f.write_str("Space"),
            HotkeyKey::Tab => f.write_str("Tab"),
            HotkeyKey::Function(number) => write!(f, "F{number}"),
            HotkeyKey::Character(character) => write!(f, "{character}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        for text in ["Ctrl+Space", "Tab", "F8", "Ctrl+Alt+Shift+K", "Alt+1"] {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
        assert_eq!(" control + space".parse(), Ok(Hotkey::default()));
    }

    #[test]
    fn refuses_keys_that_would_block_typing() {
        for text in ["", "Space", "a", "Shift+A", "Ctrl+", "Hyper+X", "F13", "Enter"] {
            assert_eq!(text.parse::<Hotkey>(), Err(()), "{text}");
        }
    }
}
