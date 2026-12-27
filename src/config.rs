//! Settings from `~/.config/cinder/`, on top of built-in defaults.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use winit::keyboard::ModifiersState;

use crate::bindings::{Bindings, parse_modifier};
use crate::color::{Palette, Rgb};

pub const EXAMPLE: &str = include_str!("../assets/config.example.toml");

const DEFAULT_THEME: &str = include_str!("../themes/cinder.toml");

/// Themes that work without any file. A file of the same name goes first.
pub const BUILT_IN_THEMES: [(&str, &str); 6] = [
    ("cinder", DEFAULT_THEME),
    ("cinder-light", include_str!("../themes/cinder-light.toml")),
    ("gruvbox-dark", include_str!("../themes/gruvbox-dark.toml")),
    ("nord", include_str!("../themes/nord.toml")),
    (
        "catppuccin-mocha",
        include_str!("../themes/catppuccin-mocha.toml"),
    ),
    ("dracula", include_str!("../themes/dracula.toml")),
];

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Font {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
    pub ligatures: bool,
    pub features: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Cover,
    Contain,
    Stretch,
    Center,
    Tile,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Window {
    pub columns: usize,
    pub rows: usize,
    pub padding_x: u32,
    pub padding_y: u32,
    pub opacity: f32,
    pub blur: bool,
    pub decorations: bool,
    pub background_image: PathBuf,
    pub background_image_opacity: f32,
    pub background_image_fit: Fit,
    pub urgent_on_bell: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cursor {
    pub shape: Shape,
    pub blink: bool,
    pub blink_interval: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scrollback {
    pub lines: usize,
    pub wheel_lines: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
    pub working_directory: PathBuf,
    pub term: String,
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mouse {
    pub copy_on_select: bool,
    pub hide_when_typing: bool,
    pub link_modifier: String,
    pub link_opener: String,
    pub word_separators: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clipboard {
    pub allow_write: bool,
    pub allow_read: bool,
}

/// The file as written.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    theme: String,
    font: Font,
    window: Window,
    cursor: Cursor,
    scrollback: Scrollback,
    shell: Shell,
    mouse: Mouse,
    clipboard: Clipboard,
    keybindings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub font: Font,
    pub window: Window,
    pub cursor: Cursor,
    pub scrollback: Scrollback,
    pub shell: Shell,
    pub mouse: Mouse,
    /// Held to open links; empty if a plain click does.
    pub link_modifier: ModifiersState,
    pub clipboard: Clipboard,
    pub bindings: Bindings,
    pub palette: Palette,
}

impl Default for Font {
    fn default() -> Self {
        Font {
            family: "monospace".into(),
            size: 11.0,
            line_height: 1.0,
            ligatures: true,
            features: Vec::new(),
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Window {
            columns: 100,
            rows: 30,
            padding_x: 6,
            padding_y: 6,
            opacity: 1.0,
            blur: false,
            decorations: true,
            background_image: PathBuf::new(),
            background_image_opacity: 0.3,
            background_image_fit: Fit::Cover,
            urgent_on_bell: true,
        }
    }
}

impl Default for Cursor {
    fn default() -> Self {
        Cursor {
            shape: Shape::Block,
            blink: false,
            blink_interval: 530,
        }
    }
}

impl Default for Scrollback {
    fn default() -> Self {
        Scrollback {
            lines: 10_000,
            wheel_lines: 3,
        }
    }
}

impl Default for Shell {
    fn default() -> Self {
        Shell {
            program: String::new(),
            args: Vec::new(),
            working_directory: PathBuf::new(),
            term: "xterm-cinder".into(),
            env: BTreeMap::new(),
        }
    }
}

impl Default for Mouse {
    fn default() -> Self {
        Mouse {
            copy_on_select: false,
            hide_when_typing: false,
            link_modifier: "ctrl".into(),
            link_opener: "xdg-open".into(),
            word_separators: " \t,;│`|\"'()[]{}<>".into(),
        }
    }
}

impl Default for Clipboard {
    fn default() -> Self {
        Clipboard {
            allow_write: true,
            allow_read: false,
        }
    }
}

impl Default for ConfigFile {
    fn default() -> Self {
        ConfigFile {
            theme: "cinder".into(),
            font: Font::default(),
            window: Window::default(),
            cursor: Cursor::default(),
            scrollback: Scrollback::default(),
            shell: Shell::default(),
            mouse: Mouse::default(),
            clipboard: Clipboard::default(),
            keybindings: BTreeMap::new(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let file = ConfigFile::default();
        // The tests check that the built-in themes parse.
        let black = || {
            Palette::new(
                Rgb(255, 255, 255),
                Rgb(0, 0, 0),
                Rgb(255, 255, 255),
                [Rgb(0, 0, 0); 16],
            )
        };
        Config {
            font: file.font,
            window: file.window,
            cursor: file.cursor,
            scrollback: file.scrollback,
            shell: file.shell,
            mouse: file.mouse,
            link_modifier: ModifiersState::CONTROL,
            clipboard: file.clipboard,
            bindings: Bindings::default(),
            palette: parse_theme(DEFAULT_THEME, None).unwrap_or_else(|_| black()),
        }
    }
}

/// `$XDG_CONFIG_HOME/cinder`, or `~/.config/cinder`.
pub fn directory() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute("XDG_CONFIG_HOME").or_else(|| Some(absolute("HOME")?.join(".config")))?;
    Some(base.join("cinder"))
}

/// Reads the settings in `dir`. A missing file means defaults; a mistake is an
/// error that says where it is.
pub fn load(dir: &Path) -> Result<Config, String> {
    let path = dir.join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(format!("config.toml: {e}")),
    };
    parse(&text, dir).map_err(|e| format!("config.toml: {e}"))
}

fn parse(text: &str, dir: &Path) -> Result<Config, String> {
    let mut file: ConfigFile = toml::from_str(text).map_err(|e| describe(&e, text))?;

    let between = |name: &str, value: f32, min: f32, max: f32| {
        if (min..=max).contains(&value) {
            Ok(())
        } else {
            Err(format!(
                "{name} must be between {min} and {max}, not {value}"
            ))
        }
    };
    between("font.size", file.font.size, 4.0, 200.0)?;
    between("font.line_height", file.font.line_height, 0.5, 3.0)?;
    between("window.opacity", file.window.opacity, 0.0, 1.0)?;
    between(
        "window.background_image_opacity",
        file.window.background_image_opacity,
        0.0,
        1.0,
    )?;
    between("window.columns", file.window.columns as f32, 1.0, 2000.0)?;
    between("window.rows", file.window.rows as f32, 1.0, 1000.0)?;
    between(
        "window.padding_x",
        file.window.padding_x as f32,
        0.0,
        1000.0,
    )?;
    between(
        "window.padding_y",
        file.window.padding_y as f32,
        0.0,
        1000.0,
    )?;
    between(
        "cursor.blink_interval",
        file.cursor.blink_interval as f32,
        50.0,
        10_000.0,
    )?;
    between(
        "scrollback.lines",
        file.scrollback.lines as f32,
        0.0,
        10_000_000.0,
    )?;
    for feature in &file.font.features {
        let tag = feature.strip_prefix('-').unwrap_or(feature);
        if tag.len() != 4 || !tag.is_ascii() {
            return Err(format!(
                "font.features: \"{feature}\" is not a four-letter feature name"
            ));
        }
    }

    let link_modifier = match file.mouse.link_modifier.as_str() {
        "none" => ModifiersState::empty(),
        name => parse_modifier(name).ok_or_else(|| {
            format!("mouse.link_modifier: \"{name}\" is not ctrl, shift, alt, super or none")
        })?,
    };
    let mut bindings = Bindings::default();
    for (keys, action) in &file.keybindings {
        bindings
            .set(keys, action)
            .map_err(|e| format!("keybindings: {e}"))?;
    }

    file.window.background_image = resolve(&file.window.background_image, dir);
    let image = &file.window.background_image;
    if !image.as_os_str().is_empty() && !image.is_file() {
        return Err(format!(
            "window.background_image: no such file: {}",
            image.display()
        ));
    }
    file.shell.working_directory = resolve(&file.shell.working_directory, dir);

    Ok(Config {
        palette: load_theme(&file.theme, dir)?,
        font: file.font,
        window: file.window,
        cursor: file.cursor,
        scrollback: file.scrollback,
        shell: file.shell,
        mouse: file.mouse,
        link_modifier,
        clipboard: file.clipboard,
        bindings,
    })
}

/// Expands `~` and makes a path relative to the config folder absolute.
fn resolve(path: &Path, dir: &Path) -> PathBuf {
    if path.as_os_str().is_empty() {
        return PathBuf::new();
    }
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => Path::new(&home).join(rest),
        _ => dir.join(path),
    }
}

/// A TOML error in one or two short lines.
fn describe(error: &toml::de::Error, text: &str) -> String {
    let line = error.span().map(|span| {
        let before = &text.as_bytes()[..span.start.min(text.len())];
        before.iter().filter(|b| **b == b'\n').count() + 1
    });
    let message = error.message().trim().replace('\n', "; ");
    match line {
        Some(line) => format!("line {line}: {message}"),
        None => message,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    foreground: Option<String>,
    background: Option<String>,
    cursor: Option<String>,
    cursor_text: Option<String>,
    selection_background: Option<String>,
    selection_foreground: Option<String>,
    #[serde(default)]
    normal: BTreeMap<String, String>,
    #[serde(default)]
    bright: BTreeMap<String, String>,
    #[serde(default)]
    indexed: BTreeMap<String, String>,
}

fn load_theme(name: &str, dir: &Path) -> Result<Palette, String> {
    if name.is_empty() || name.contains('/') {
        return Err(format!("theme: \"{name}\" is not a theme name"));
    }
    let themes = dir.join("themes");
    let base = parse_theme(DEFAULT_THEME, None).ok();
    match std::fs::read_to_string(themes.join(format!("{name}.toml"))) {
        Ok(text) => {
            return parse_theme(&text, base).map_err(|e| format!("themes/{name}.toml: {e}"));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("themes/{name}.toml: {e}")),
    }
    if let Some((_, text)) = BUILT_IN_THEMES.iter().find(|(n, _)| *n == name) {
        return parse_theme(text, base);
    }
    let mut known: Vec<String> = BUILT_IN_THEMES.iter().map(|(n, _)| n.to_string()).collect();
    for entry in std::fs::read_dir(themes).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "toml") {
            known.extend(path.file_stem().map(|s| s.to_string_lossy().into_owned()));
        }
    }
    known.sort();
    known.dedup();
    Err(format!(
        "theme \"{name}\" not found; there are: {}",
        known.join(", ")
    ))
}

/// Reads a theme. Colours it leaves out come from `base`.
fn parse_theme(text: &str, base: Option<Palette>) -> Result<Palette, String> {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let file: ThemeFile = toml::from_str(text).map_err(|e| describe(&e, text))?;
    let color = |name: &str, value: &str| {
        Rgb::parse(value).ok_or_else(|| format!("{name}: \"{value}\" is not a colour like #4c7dff"))
    };
    let optional = |name: &str, value: &Option<String>| match value {
        Some(value) => color(name, value).map(Some),
        None => Ok(None),
    };
    let or_base = |name: &str, value: &Option<String>, base: Option<Rgb>| {
        optional(name, value)?
            .or(base)
            .ok_or_else(|| format!("{name} is missing"))
    };

    let fg = or_base("foreground", &file.foreground, base.as_ref().map(|b| b.fg))?;
    let bg = or_base("background", &file.background, base.as_ref().map(|b| b.bg))?;
    let cursor = optional("cursor", &file.cursor)?.unwrap_or(fg);
    let mut ansi = [Rgb(0, 0, 0); 16];
    if let Some(base) = &base {
        ansi.copy_from_slice(&base.indexed[..16]);
    }
    for (section, start, colors) in [("normal", 0, &file.normal), ("bright", 8, &file.bright)] {
        for (name, value) in colors {
            let i = NAMES.iter().position(|n| n == name).ok_or_else(|| {
                format!(
                    "{section}.{name} is not a colour name; use {}",
                    NAMES.join(", ")
                )
            })?;
            ansi[start + i] = color(&format!("{section}.{name}"), value)?;
        }
    }
    let mut palette = Palette::new(fg, bg, cursor, ansi);
    palette.cursor_text = optional("cursor_text", &file.cursor_text)?;
    palette.selection_fg = optional("selection_foreground", &file.selection_foreground)?;
    if let Some(c) = optional("selection_background", &file.selection_background)? {
        palette.selection_bg = c;
    }
    for (index, value) in &file.indexed {
        let i: u8 = index
            .parse()
            .map_err(|_| format!("indexed.{index}: must be a number from 0 to 255"))?;
        palette.indexed[i as usize] = color(&format!("indexed.{index}"), value)?;
    }
    Ok(palette)
}

/// Writes the example files, leaving alone any that exist. Returns what
/// happened to each.
pub fn write_example(dir: &Path) -> io::Result<Vec<(PathBuf, bool)>> {
    let theme = format!(
        "# An example theme. Copy or rename it, then select it in config.toml with\n\
         # theme = \"example\". Colours you leave out come from the default theme.\n#\n{DEFAULT_THEME}"
    );
    std::fs::create_dir_all(dir.join("themes"))?;
    let mut done = Vec::new();
    for (path, text) in [
        (dir.join("config.toml"), EXAMPLE),
        (dir.join("themes/example.toml"), &theme),
    ] {
        // `create_new` never replaces a file, nor follows a dangling link.
        let written = match std::fs::File::create_new(&path) {
            Ok(mut file) => io::Write::write_all(&mut file, text.as_bytes()).map(|()| true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        };
        done.push((path, written?));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder, removed again when dropped.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("cinder-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Dir(path)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn error(text: &str) -> String {
        parse(text, Path::new("/nonexistent")).unwrap_err()
    }

    #[test]
    fn missing_config_means_defaults() {
        assert_eq!(load(Path::new("/nonexistent")).unwrap(), Config::default());
    }

    #[test]
    fn example_lists_exactly_the_defaults() {
        let none = Path::new("/nonexistent");
        assert_eq!(parse(EXAMPLE, none).unwrap(), Config::default());
        // Uncommenting every option must change nothing, apart from EDITOR.
        let is_option = |l: &str| l.starts_with('#') && !l.starts_with("# ") && l.contains(" = ");
        let options: String = EXAMPLE
            .lines()
            .filter(|l| !l.contains("EDITOR"))
            .map(|l| if is_option(l) { &l[1..] } else { l })
            .map(|l| format!("{l}\n"))
            .collect();
        let mut parsed = parse(&options, none).unwrap();
        let mut default = Config::default();
        assert_eq!(parsed.palette, default.palette);
        // Bindings are equal but in another order.
        for (keys, action) in crate::bindings::DEFAULTS {
            assert!(
                options.contains(&format!("\"{keys}\" = \"{action}\"")),
                "{keys}"
            );
        }
        parsed.bindings = Bindings::default();
        default.bindings = Bindings::default();
        assert_eq!(parsed, default);
    }

    #[test]
    fn documentation_covers_every_option_action_and_key() {
        let docs = include_str!("../docs/config.md");
        for line in EXAMPLE
            .lines()
            .filter(|l| l.contains(" = ") && !l.starts_with("# "))
        {
            let option = line.trim_start_matches('#').split(" = ").next().unwrap();
            assert!(docs.contains(option), "{option} is not documented");
        }
        for (name, _) in crate::bindings::ACTIONS {
            assert!(
                docs.contains(&format!("`{name}`")),
                "action {name} is not documented"
            );
        }
        for (name, _) in crate::bindings::NAMED_KEYS {
            assert!(docs.contains(name), "key {name} is not documented");
        }
        for (name, _) in BUILT_IN_THEMES {
            assert!(
                docs.contains(&format!("`{name}`")),
                "theme {name} is not documented"
            );
        }
    }

    #[test]
    fn built_in_themes_are_complete() {
        for (name, text) in BUILT_IN_THEMES {
            let palette = parse_theme(text, None).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(
                palette.indexed[..16].iter().all(|c| *c != Rgb(0, 0, 0)),
                "{name}"
            );
        }
    }

    #[test]
    fn reads_options_and_themes() {
        let dir = Dir::new("themes");
        dir.write("pic.png", "");
        dir.write(
            "themes/mine.toml",
            "background = \"#010203\"\n[normal]\nred = \"#f00\"\n",
        );
        dir.write(
            "config.toml",
            "theme = \"mine\"\n[font]\nsize = 14\n[window]\nbackground_image = \"pic.png\"\n\
             [keybindings]\n\"ctrl+shift+c\" = \"none\"\n",
        );
        let config = load(&dir.0).unwrap();
        assert_eq!(config.font.size, 14.0);
        assert_eq!(config.palette.bg, Rgb(1, 2, 3));
        assert_eq!(config.palette.indexed[1], Rgb(255, 0, 0));
        assert_eq!(
            config.palette.indexed[2],
            Config::default().palette.indexed[2]
        );
        assert_eq!(config.window.background_image, dir.0.join("pic.png"));
    }

    #[test]
    fn errors_say_what_and_where() {
        assert!(error("[font]\nsize = \"big\"").contains("line 2"));
        assert!(error("[font]\nsiez = 3").contains("siez"));
        assert!(error("theme = ").contains("line 1"));
        assert!(error("[window]\nopacity = 2.0").contains("window.opacity"));
        assert!(error("theme = \"nope\"").contains("gruvbox-dark"));
        assert!(error("theme = \"../x\"").contains("theme name"));
        assert!(error("[keybindings]\n\"ctrl+c\" = \"fly\"").contains("fly"));
        assert!(error("[window]\nbackground_image = \"/no.png\"").contains("/no.png"));
        assert!(error("[cursor]\nshape = \"star\"").contains("star"));
        let dir = Dir::new("errors");
        dir.write("config.toml", "theme = \"bad\"");
        dir.write("themes/bad.toml", "background = \"blue-ish\"");
        let message = load(&dir.0).unwrap_err();
        assert!(
            message.contains("themes/bad.toml") && message.contains("blue-ish"),
            "{message}"
        );
    }

    #[test]
    fn example_never_overwrites() {
        let dir = Dir::new("init");
        dir.write("config.toml", "mine");
        let done = write_example(&dir.0).unwrap();
        assert_eq!(done.iter().map(|d| d.1).collect::<Vec<_>>(), [false, true]);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("config.toml")).unwrap(),
            "mine"
        );
        assert!(write_example(&dir.0).unwrap().iter().all(|d| !d.1));
        dir.write("config.toml", "theme = \"example\"");
        assert_eq!(load(&dir.0).unwrap(), Config::default());
    }
}
