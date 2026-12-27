//! Turning key presses into the bytes programs expect.

use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

/// Encodes a key press. `text` is what the key would type, layout applied.
pub fn encode(
    key: &Key,
    text: Option<&str>,
    mods: ModifiersState,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let modifier = 1
        + mods.shift_key() as u8
        + 2 * mods.alt_key() as u8
        + 4 * mods.control_key() as u8
        + 8 * mods.super_key() as u8;
    // `ESC [ 1 ; mod X`, or the short form without modifiers.
    let letter = |c: char, ss3: bool| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{c}").into_bytes()
        } else if ss3 {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if modifier > 1 {
            format!("\x1b[{n};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        })
    };
    let with_alt = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.alt_key() {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        Some(out)
    };

    match key {
        Key::Named(named) => match named {
            NamedKey::ArrowUp => return letter('A', app_cursor),
            NamedKey::ArrowDown => return letter('B', app_cursor),
            NamedKey::ArrowRight => return letter('C', app_cursor),
            NamedKey::ArrowLeft => return letter('D', app_cursor),
            NamedKey::Home => return letter('H', app_cursor),
            NamedKey::End => return letter('F', app_cursor),
            NamedKey::Insert => return tilde(2),
            NamedKey::Delete => return tilde(3),
            NamedKey::PageUp => return tilde(5),
            NamedKey::PageDown => return tilde(6),
            NamedKey::F1 => return letter('P', true),
            NamedKey::F2 => return letter('Q', true),
            NamedKey::F3 => return letter('R', true),
            NamedKey::F4 => return letter('S', true),
            NamedKey::F5 => return tilde(15),
            NamedKey::F6 => return tilde(17),
            NamedKey::F7 => return tilde(18),
            NamedKey::F8 => return tilde(19),
            NamedKey::F9 => return tilde(20),
            NamedKey::F10 => return tilde(21),
            NamedKey::F11 => return tilde(23),
            NamedKey::F12 => return tilde(24),
            NamedKey::Enter => return with_alt(b"\r"),
            NamedKey::Escape => return with_alt(b"\x1b"),
            NamedKey::Tab if mods.shift_key() => return Some(b"\x1b[Z".to_vec()),
            NamedKey::Tab => return with_alt(b"\t"),
            NamedKey::Backspace if mods.control_key() => return with_alt(b"\x08"),
            NamedKey::Backspace => return with_alt(b"\x7f"),
            NamedKey::Space if mods.control_key() => return with_alt(b"\0"),
            _ => {}
        },
        Key::Character(s) if mods.control_key() => {
            if let Some(byte) = single_char(s).and_then(control_byte) {
                return with_alt(&[byte]);
            }
        }
        _ => {}
    }
    let text = text.filter(|t| !t.is_empty())?;
    with_alt(text.as_bytes())
}

/// The key for shortcuts. On layouts without Latin letters, such as Greek or
/// Russian, that is the letter at the same place on a US keyboard.
pub fn for_shortcuts(key: Key, physical: PhysicalKey) -> Key {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    let foreign = |s: &str| s.chars().any(|c| c.is_alphabetic() && c > '\u{24f}');
    if let (Key::Character(s), PhysicalKey::Code(code)) = (&key, physical)
        && foreign(s)
        && let Some(i) = LETTERS.iter().position(|l| *l == code)
    {
        return Key::Character(((b'a' + i as u8) as char).to_string().into());
    }
    key
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// What Ctrl makes of a character, following xterm.
fn control_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@'..='_' => c as u8 - b'@',
        '2' | '`' => 0,
        '3'..='7' => c as u8 - b'3' + 0x1b,
        '8' | '?' => 0x7f,
        '/' => 0x1f,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    fn text(s: &str, mods: ModifiersState) -> String {
        let bytes = encode(&Key::Character(s.into()), Some(s), mods, false);
        String::from_utf8(bytes.unwrap()).unwrap()
    }

    fn named(key: NamedKey, mods: ModifiersState, app_cursor: bool) -> String {
        String::from_utf8(encode(&Key::Named(key), None, mods, app_cursor).unwrap()).unwrap()
    }

    #[test]
    fn text_and_control_characters() {
        assert_eq!(text("a", NONE), "a");
        assert_eq!(text("é", NONE), "é");
        assert_eq!(text("a", ALT), "\x1ba");
        assert_eq!(text("c", CTRL), "\x03");
        assert_eq!(text("C", CTRL | SHIFT), "\x03");
        assert_eq!(text("[", CTRL), "\x1b");
        assert_eq!(text("/", CTRL), "\x1f");
        assert_eq!(text("a", CTRL | ALT), "\x1b\x01");
        assert_eq!(named(NamedKey::Space, CTRL, false), "\0");
    }

    #[test]
    fn special_keys() {
        assert_eq!(named(NamedKey::ArrowUp, NONE, false), "\x1b[A");
        assert_eq!(named(NamedKey::ArrowUp, NONE, true), "\x1bOA");
        assert_eq!(named(NamedKey::ArrowLeft, CTRL, true), "\x1b[1;5D");
        assert_eq!(named(NamedKey::Delete, SHIFT, false), "\x1b[3;2~");
        assert_eq!(named(NamedKey::F1, NONE, false), "\x1bOP");
        assert_eq!(named(NamedKey::F12, ALT, false), "\x1b[24;3~");
        assert_eq!(named(NamedKey::Tab, SHIFT, false), "\x1b[Z");
        assert_eq!(named(NamedKey::Backspace, NONE, false), "\x7f");
        assert_eq!(named(NamedKey::Enter, ALT, false), "\x1b\r");
    }

    #[test]
    fn shortcuts_work_on_other_alphabets() {
        let get = |s: &str, code| match for_shortcuts(Key::Character(s.into()), code) {
            Key::Character(s) => s.to_string(),
            _ => String::new(),
        };
        assert_eq!(get("с", PhysicalKey::Code(KeyCode::KeyC)), "c");
        // AZERTY has Latin letters, in other places.
        assert_eq!(get("a", PhysicalKey::Code(KeyCode::KeyQ)), "a");
        assert_eq!(get("é", PhysicalKey::Code(KeyCode::Digit2)), "é");
    }

    #[test]
    fn modifiers_alone_send_nothing() {
        assert_eq!(
            encode(&Key::Named(NamedKey::Shift), None, SHIFT, false),
            None
        );
    }
}
