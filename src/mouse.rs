//! Telling programs about the mouse.

use winit::event::MouseButton;
use winit::keyboard::ModifiersState;

use crate::term::Modes;

pub const WHEEL_UP: u16 = 64;
pub const WHEEL_DOWN: u16 = 65;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Press,
    Release,
    Motion,
}

/// The number programs know a button by.
pub fn button_code(button: MouseButton) -> Option<u16> {
    Some(match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Back => 128,
        MouseButton::Forward => 129,
        MouseButton::Other(_) => return None,
    })
}

/// Encodes a mouse event, if the program wants to know about it. `button` is
/// `None` for moving without one held. Positions count from zero.
pub fn encode(
    modes: &Modes,
    kind: Kind,
    button: Option<u16>,
    mods: ModifiersState,
    cell: (usize, usize),
    pixel: (usize, usize),
) -> Option<Vec<u8>> {
    let wanted = match (modes.mouse, kind) {
        (0, _) => false,
        (9, _) => kind == Kind::Press && button.is_some_and(|b| b < 3),
        (_, Kind::Press | Kind::Release) => true,
        (1002, Kind::Motion) => button.is_some(),
        (mode, Kind::Motion) => mode == 1003,
    };
    if !wanted {
        return None;
    }
    let mut code = button.unwrap_or(3);
    if kind == Kind::Motion {
        code += 32;
    }
    if modes.mouse != 9 {
        code += 4 * mods.shift_key() as u16 + 8 * mods.alt_key() as u16;
        code += 16 * mods.control_key() as u16;
    }
    if modes.mouse_sgr || modes.mouse_pixels {
        let (x, y) = if modes.mouse_pixels { pixel } else { cell };
        let end = if kind == Kind::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{end}", x + 1, y + 1).into_bytes());
    }
    // The old form has one byte for each number and doesn't say which button
    // was released.
    if kind == Kind::Release {
        code |= 3;
    }
    let byte = |v: usize| u8::try_from(v + 33).ok();
    let code = u8::try_from(code + 32).ok()?;
    Some(vec![0x1b, b'[', b'M', code, byte(cell.0)?, byte(cell.1)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();

    fn get(mouse: u16, sgr: bool, kind: Kind, button: Option<u16>) -> Option<String> {
        let modes = Modes {
            mouse,
            mouse_sgr: sgr,
            ..Modes::default()
        };
        let bytes = encode(&modes, kind, button, NONE, (4, 9), (44, 99))?;
        Some(String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn reports_only_what_was_asked_for() {
        assert_eq!(get(0, true, Kind::Press, Some(0)), None);
        assert_eq!(get(9, false, Kind::Release, Some(0)), None);
        assert_eq!(get(1000, true, Kind::Motion, Some(0)), None);
        assert_eq!(get(1002, true, Kind::Motion, None), None);
        assert_eq!(
            get(1002, true, Kind::Motion, Some(0)).unwrap(),
            "\x1b[<32;5;10M"
        );
        assert_eq!(
            get(1003, true, Kind::Motion, None).unwrap(),
            "\x1b[<35;5;10M"
        );
    }

    #[test]
    fn encodes_in_every_format() {
        assert_eq!(
            get(1000, true, Kind::Press, Some(2)).unwrap(),
            "\x1b[<2;5;10M"
        );
        assert_eq!(
            get(1000, true, Kind::Release, Some(2)).unwrap(),
            "\x1b[<2;5;10m"
        );
        assert_eq!(
            get(1000, false, Kind::Press, Some(WHEEL_UP)).unwrap(),
            "\x1b[M`%*"
        );
        assert_eq!(
            get(1000, false, Kind::Release, Some(0)).unwrap(),
            "\x1b[M#%*"
        );
        let modes = Modes {
            mouse: 1000,
            mouse_pixels: true,
            ..Modes::default()
        };
        let ctrl = ModifiersState::CONTROL;
        let bytes = encode(&modes, Kind::Press, Some(0), ctrl, (4, 9), (44, 99));
        assert_eq!(bytes.unwrap(), b"\x1b[<16;45;100M");
        // Too far to the right for the old format.
        let modes = Modes {
            mouse: 1000,
            ..Modes::default()
        };
        assert_eq!(
            encode(&modes, Kind::Press, Some(0), NONE, (300, 0), (0, 0)),
            None
        );
    }
}
