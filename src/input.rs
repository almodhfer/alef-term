//! Clipboard and shortcut handling independent of a native window.
use std::path::Path;
use winit::keyboard::{Key, KeyCode, PhysicalKey};

/// The Latin letter or sign on a physical key, as on a US keyboard.
fn latin_key(code: KeyCode) -> Option<&'static str> {
    Some(match code {
        KeyCode::KeyA => "a", KeyCode::KeyB => "b", KeyCode::KeyC => "c",
        KeyCode::KeyD => "d", KeyCode::KeyE => "e", KeyCode::KeyF => "f",
        KeyCode::KeyG => "g", KeyCode::KeyH => "h", KeyCode::KeyI => "i",
        KeyCode::KeyJ => "j", KeyCode::KeyK => "k", KeyCode::KeyL => "l",
        KeyCode::KeyM => "m", KeyCode::KeyN => "n", KeyCode::KeyO => "o",
        KeyCode::KeyP => "p", KeyCode::KeyQ => "q", KeyCode::KeyR => "r",
        KeyCode::KeyS => "s", KeyCode::KeyT => "t", KeyCode::KeyU => "u",
        KeyCode::KeyV => "v", KeyCode::KeyW => "w", KeyCode::KeyX => "x",
        KeyCode::KeyY => "y", KeyCode::KeyZ => "z",
        KeyCode::BracketLeft => "[", KeyCode::BracketRight => "]",
        KeyCode::Backslash => "\\", KeyCode::Slash => "/",
        KeyCode::Digit1 => "1", KeyCode::Digit2 => "2", KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4", KeyCode::Digit5 => "5", KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7", KeyCode::Digit8 => "8", KeyCode::Digit9 => "9",
        KeyCode::Digit0 => "0", KeyCode::Equal => "=", KeyCode::Minus => "-",
        _ => return None,
    })
}

/// The key a program is told about when Ctrl is held. A control code exists
/// only for Latin letters, so with Arabic, Cyrillic or another such layout in
/// use it is the letter printed on the same key: Ctrl+C stays Ctrl+C.
pub fn control_key(logical: &Key, physical: PhysicalKey) -> Key {
    match (logical, physical) {
        (Key::Character(c), PhysicalKey::Code(code)) if c.chars().next().is_some_and(|c| c >= '\u{370}') => {
            latin_key(code).map_or_else(|| logical.clone(), |text| Key::Character(text.into()))
        }
        _ => logical.clone(),
    }
}

/// Keep Command shortcuts available while typing on an Arabic keyboard.
/// ASCII layouts retain their logical bindings (including Dvorak/AZERTY).
pub fn command_key(logical: &Key, physical: PhysicalKey) -> Key {
    if let Key::Character(c) = logical {
        if c.is_ascii() {
            return Key::Character(c.to_ascii_lowercase().into());
        }
    }
    let PhysicalKey::Code(code) = physical else { return logical.clone() };
    latin_key(code).map_or_else(|| logical.clone(), |text| Key::Character(text.into()))
}

fn bidi_control(c: char) -> bool {
    matches!(c as u32, 0x061c | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
}

/// Preserve UTF-8 and Arabic joiners/marks; normalize all line endings once.
/// Pasted controls must not terminate bracketed paste or become key events.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let mut cleaned = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') { chars.next(); }
                cleaned.push('\r');
            }
            '\n' => cleaned.push('\r'),
            '\t' => cleaned.push(c),
            _ if !c.is_control() && !bidi_control(c) => cleaned.push(c),
            _ => {}
        }
    }
    if bracketed && !cleaned.is_empty() {
        format!("\x1b[200~{cleaned}\x1b[201~").into_bytes()
    } else {
        cleaned.into_bytes()
    }
}

/// Quote a dropped path as one shell argument, never as shell syntax.
pub fn quoted_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(|c| c.is_control() || bidi_control(c)) { return None; }
    Some(format!("'{}' ", text.replace('\'', "'\\''")))
}
