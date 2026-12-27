//! Key bindings: `"ctrl+shift+c" = "copy"`.

use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Copy,
    Paste,
    PastePrimary,
    ScrollPageUp,
    ScrollPageDown,
    ScrollLineUp,
    ScrollLineDown,
    ScrollToTop,
    ScrollToBottom,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    NewWindow,
    ReloadConfig,
    ToggleFullscreen,
    /// Types this text.
    Text(String),
    /// Leaves the key to the program.
    None,
}

/// Every action by name, except `text:`.
pub const ACTIONS: [(&str, Action); 16] = [
    ("copy", Action::Copy),
    ("paste", Action::Paste),
    ("paste_primary", Action::PastePrimary),
    ("scroll_page_up", Action::ScrollPageUp),
    ("scroll_page_down", Action::ScrollPageDown),
    ("scroll_line_up", Action::ScrollLineUp),
    ("scroll_line_down", Action::ScrollLineDown),
    ("scroll_to_top", Action::ScrollToTop),
    ("scroll_to_bottom", Action::ScrollToBottom),
    ("increase_font_size", Action::IncreaseFontSize),
    ("decrease_font_size", Action::DecreaseFontSize),
    ("reset_font_size", Action::ResetFontSize),
    ("new_window", Action::NewWindow),
    ("reload_config", Action::ReloadConfig),
    ("toggle_fullscreen", Action::ToggleFullscreen),
    ("none", Action::None),
];

pub const DEFAULTS: [(&str, &str); 16] = [
    ("ctrl+shift+c", "copy"),
    ("ctrl+shift+v", "paste"),
    ("shift+insert", "paste_primary"),
    ("shift+pageup", "scroll_page_up"),
    ("shift+pagedown", "scroll_page_down"),
    ("shift+home", "scroll_to_top"),
    ("shift+end", "scroll_to_bottom"),
    ("ctrl+shift+up", "scroll_line_up"),
    ("ctrl+shift+down", "scroll_line_down"),
    ("ctrl+plus", "increase_font_size"),
    ("ctrl+equal", "increase_font_size"),
    ("ctrl+minus", "decrease_font_size"),
    ("ctrl+0", "reset_font_size"),
    ("ctrl+shift+n", "new_window"),
    ("ctrl+shift+r", "reload_config"),
    ("f11", "toggle_fullscreen"),
];

/// Names of keys that don't type a character.
pub const NAMED_KEYS: [(&str, NamedKey); 30] = [
    ("up", NamedKey::ArrowUp),
    ("down", NamedKey::ArrowDown),
    ("left", NamedKey::ArrowLeft),
    ("right", NamedKey::ArrowRight),
    ("home", NamedKey::Home),
    ("end", NamedKey::End),
    ("pageup", NamedKey::PageUp),
    ("pagedown", NamedKey::PageDown),
    ("insert", NamedKey::Insert),
    ("delete", NamedKey::Delete),
    ("backspace", NamedKey::Backspace),
    ("enter", NamedKey::Enter),
    ("tab", NamedKey::Tab),
    ("escape", NamedKey::Escape),
    ("space", NamedKey::Space),
    ("menu", NamedKey::ContextMenu),
    ("copy", NamedKey::Copy),
    ("paste", NamedKey::Paste),
    ("f1", NamedKey::F1),
    ("f2", NamedKey::F2),
    ("f3", NamedKey::F3),
    ("f4", NamedKey::F4),
    ("f5", NamedKey::F5),
    ("f6", NamedKey::F6),
    ("f7", NamedKey::F7),
    ("f8", NamedKey::F8),
    ("f9", NamedKey::F9),
    ("f10", NamedKey::F10),
    ("f11", NamedKey::F11),
    ("f12", NamedKey::F12),
];

#[derive(Clone, Debug, PartialEq)]
struct Binding {
    mods: ModifiersState,
    key: Key,
    action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bindings(Vec<Binding>);

impl Default for Bindings {
    fn default() -> Self {
        let mut bindings = Bindings(Vec::new());
        for (keys, action) in DEFAULTS {
            // The tests check that all of these parse.
            let _ = bindings.set(keys, action);
        }
        bindings
    }
}

impl Bindings {
    /// Adds a binding, replacing any other for the same keys.
    pub fn set(&mut self, keys: &str, action: &str) -> Result<(), String> {
        let (mods, key) = parse_keys(keys)?;
        let action = match action.strip_prefix("text:") {
            Some(text) => Action::Text(text.into()),
            None => ACTIONS
                .iter()
                .find(|(name, _)| *name == action)
                .map(|(_, action)| action.clone())
                .ok_or_else(|| format!("unknown action \"{action}\" for \"{keys}\""))?,
        };
        self.0.retain(|b| (b.mods, &b.key) != (mods, &key));
        self.0.push(Binding { mods, key, action });
        Ok(())
    }

    /// Finds the action for a key press. `plain` is the key without modifiers
    /// and `typed` the one with Shift applied, so that both "ctrl+shift+equal"
    /// and "ctrl+plus" match on a keyboard where plus needs Shift.
    pub fn find(&self, plain: &Key, typed: &Key, mods: ModifiersState) -> Option<&Action> {
        let same = |a: &Key, b: &Key| match (a, b) {
            (Key::Character(a), Key::Character(b)) => a.to_lowercase() == b.to_lowercase(),
            _ => a == b,
        };
        let unshifted = mods - ModifiersState::SHIFT;
        let exact = self
            .0
            .iter()
            .find(|b| b.mods == mods && same(&b.key, plain));
        let typed = || {
            let character = matches!(typed, Key::Character(_)) && !same(plain, typed);
            self.0
                .iter()
                .filter(|_| character)
                .find(|b| (b.mods == unshifted || b.mods == mods) && same(&b.key, typed))
        };
        exact
            .or_else(typed)
            .map(|b| &b.action)
            .filter(|a| **a != Action::None)
    }
}

fn parse_keys(text: &str) -> Result<(ModifiersState, Key), String> {
    // Accept "ctrl++" for the plus key too.
    let spelled = match text.strip_suffix("++") {
        Some(rest) => format!("{rest}+plus"),
        None => text.to_owned(),
    };
    let mut parts: Vec<&str> = spelled.split('+').map(str::trim).collect();
    let name = parts.pop().unwrap_or_default().to_lowercase();
    let mut mods = ModifiersState::empty();
    for part in parts {
        mods |= parse_modifier(part)
            .ok_or_else(|| format!("unknown modifier \"{part}\" in \"{text}\""))?;
    }
    let symbol = match name.as_str() {
        "plus" => "+",
        "minus" => "-",
        "equal" => "=",
        "comma" => ",",
        "period" => ".",
        other => other,
    };
    let named = NAMED_KEYS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, key)| Key::Named(*key));
    let character = || (symbol.chars().count() == 1).then(|| Key::Character(symbol.into()));
    let key = named
        .or_else(character)
        .ok_or_else(|| format!("unknown key \"{name}\" in \"{text}\""))?;
    Ok((mods, key))
}

pub fn parse_modifier(name: &str) -> Option<ModifiersState> {
    Some(match name.to_lowercase().as_str() {
        "ctrl" | "control" => ModifiersState::CONTROL,
        "shift" => ModifiersState::SHIFT,
        "alt" => ModifiersState::ALT,
        "super" => ModifiersState::SUPER,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    fn key(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn defaults_all_parse() {
        assert_eq!(Bindings::default().0.len(), DEFAULTS.len());
    }

    #[test]
    fn matches_keys() {
        let b = Bindings::default();
        assert_eq!(
            b.find(&key("c"), &key("C"), CTRL | SHIFT),
            Some(&Action::Copy)
        );
        assert_eq!(b.find(&key("c"), &key("c"), CTRL), None);
        assert_eq!(
            b.find(&key("="), &key("+"), CTRL | SHIFT),
            Some(&Action::IncreaseFontSize)
        );
        assert_eq!(
            b.find(&key("+"), &key("+"), CTRL),
            Some(&Action::IncreaseFontSize)
        );
        let up = Key::Named(NamedKey::PageUp);
        assert_eq!(b.find(&up, &up, SHIFT), Some(&Action::ScrollPageUp));
        // Typing a capital letter must never count as a shortcut.
        assert_eq!(b.find(&key("a"), &key("A"), SHIFT), None);
    }

    #[test]
    fn overrides_and_removes_defaults() {
        let mut b = Bindings::default();
        b.set("Ctrl+Shift+C", "none").unwrap();
        b.set("ctrl++", "copy").unwrap();
        assert_eq!(b.find(&key("+"), &key("+"), CTRL), Some(&Action::Copy));
        b.set("alt+enter", "text:\x1b[27~").unwrap();
        assert_eq!(b.find(&key("c"), &key("C"), CTRL | SHIFT), None);
        let enter = Key::Named(NamedKey::Enter);
        let found = b.find(&enter, &enter, ModifiersState::ALT);
        assert_eq!(found, Some(&Action::Text("\x1b[27~".into())));
    }

    #[test]
    fn explains_mistakes() {
        let mut b = Bindings::default();
        assert!(b.set("hyper+c", "copy").unwrap_err().contains("hyper"));
        assert!(b.set("ctrl+nokey", "copy").unwrap_err().contains("nokey"));
        assert!(b.set("ctrl+c", "coppy").unwrap_err().contains("coppy"));
    }
}
