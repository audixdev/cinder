# Configuring Cinder

Cinder reads its settings from `~/.config/cinder/`, or from
`$XDG_CONFIG_HOME/cinder/` if that is set. Everything is optional: without any
files, Cinder uses the defaults below.

    cinder --init-config

writes a commented `config.toml` and an example theme. It never overwrites a
file that already exists.

- `config.toml` holds the settings on this page, in [TOML](https://toml.io).
- `themes/*.toml` hold colours. See [Themes](#themes).

**Changes apply as soon as you save**, in every open window. The exceptions are
marked "new windows only".

If there is a mistake, Cinder shows what is wrong and where in a red bar at the
bottom of the window and keeps the last settings that worked. The bar goes away
when you fix the file, or when you click it.

## General

| Option | Default | Meaning |
|---|---|---|
| `theme` | `"cinder"` | Name of a [theme](#themes) |

`theme` must come before the first `[section]`.

## [font]

| Option | Default | Meaning |
|---|---|---|
| `family` | `"monospace"` | Font family, as listed by `fc-list : family` |
| `size` | `11.0` | Size in points, 4 to 200 |
| `line_height` | `1.0` | Height of a line relative to what the font asks for, 0.5 to 3 |
| `ligatures` | `true` | Join characters such as `=>` if the font can |
| `features` | `[]` | OpenType features to turn on, or off with a minus: `["ss01", "-calt"]` |

Characters the font lacks, including emoji, come from other installed fonts.
Lines, blocks and other drawing characters are drawn by Cinder itself, so
borders have no gaps. A ligature under the cursor is shown as separate
characters.

## [window]

| Option | Default | Meaning |
|---|---|---|
| `columns` | `100` | Width in characters; new windows only |
| `rows` | `30` | Height in lines; new windows only |
| `padding_x` | `6` | Space left and right of the text, in pixels |
| `padding_y` | `6` | Space above and below the text, in pixels |
| `opacity` | `1.0` | Background opacity, from 0.0 to 1.0. Text stays solid |
| `blur` | `false` | Blur what is behind the window. Needs a compositor that lets programs ask for it, such as KWin on Wayland |
| `decorations` | `true` | Title bar and borders |
| `background_image` | `""` | Path to a PNG, JPEG or WebP. `~` works, and relative paths start at the config folder |
| `background_image_opacity` | `0.3` | How strongly the image shows over the background colour, from 0.0 to 1.0 |
| `background_image_fit` | `"cover"` | `"cover"` fills the window, `"contain"` shows the whole image, `"stretch"` ignores its proportions, `"center"` keeps its size, `"tile"` repeats it |
| `urgent_on_bell` | `true` | Ask for attention when a program rings the bell while the window isn't focused |

Padding is in logical pixels: it grows along with display scaling. On X11,
opacity needs a compositor such as picom.

## [cursor]

| Option | Default | Meaning |
|---|---|---|
| `shape` | `"block"` | `"block"`, `"bar"` or `"underline"` |
| `blink` | `false` | Whether it blinks |
| `blink_interval` | `530` | Milliseconds between on and off, 50 to 10000 |

Programs can ask for another shape or for blinking, as vim does in insert mode.
In a window without focus, the block is shown as an outline.

## [scrollback]

| Option | Default | Meaning |
|---|---|---|
| `lines` | `10000` | Lines kept above the screen; 0 for none |
| `wheel_lines` | `3` | Lines moved by one notch of the mouse wheel |

## [shell]

New windows only.

| Option | Default | Meaning |
|---|---|---|
| `program` | `""` | Program to run; empty means `$SHELL` |
| `args` | `[]` | Its arguments, for example `["--login"]` |
| `working_directory` | `""` | Folder to start in; empty means where Cinder was started |
| `term` | `"xterm-cinder"` | Value of `TERM` |

`[shell.env]` sets extra environment variables:

```toml
[shell.env]
EDITOR = "nvim"
```

**SSH:** other machines don't know `xterm-cinder` unless Cinder is installed
there too. Copy its description over once per machine:

    infocmp -x xterm-cinder | ssh SERVER -- tic -x -

or set `term = "xterm-256color"`, which works everywhere but hides some
features from programs. Cinder itself falls back to `xterm-256color` when it
can't find the `xterm-cinder` entry on your own system.

## [mouse]

| Option | Default | Meaning |
|---|---|---|
| `copy_on_select` | `false` | Also put selected text on the clipboard. It always goes to the primary selection, for pasting with the middle button |
| `hide_when_typing` | `false` | Hide the pointer until the mouse moves |
| `link_modifier` | `"ctrl"` | Hold this and click to open a link: `"ctrl"`, `"shift"`, `"alt"`, `"super"` or `"none"` |
| `link_opener` | `"xdg-open"` | Program that opens links |
| `word_separators` | ``" \t,;│`\|\"'()[]{}<>"`` | Characters that end a word when double-clicking |

Drag to select, double-click for words and triple-click for lines. When a
program uses the mouse itself, as vim, tmux and htop can, hold Shift to select.

Links are web, FTP, Gemini, mail and file addresses, either written out or
marked by the program (OSC 8).

## [clipboard]

What programs may do with the clipboard by themselves (OSC 52), including
programs on the other end of an SSH connection. Copying and pasting yourself
always works.

| Option | Default | Meaning |
|---|---|---|
| `allow_write` | `true` | Programs may copy to it |
| `allow_read` | `false` | Programs may read it. Anything you copied, such as a password, becomes visible to them |

## [keybindings]

Each line is a key and an action. They add to the defaults and replace the
default for the same key. Use the action `none` to remove a default, which
leaves the key to the program in the terminal.

```toml
[keybindings]
"ctrl+shift+t" = "new_window"
"ctrl+shift+n" = "none"
"alt+g" = "text:git status\r"
```

| Action | Default key | Meaning |
|---|---|---|
| `copy` | `"ctrl+shift+c"` | Copy the selection to the clipboard |
| `paste` | `"ctrl+shift+v"` | Paste the clipboard |
| `paste_primary` | `"shift+insert"` | Paste the primary selection |
| `scroll_page_up` | `"shift+pageup"` | Scroll up a page |
| `scroll_page_down` | `"shift+pagedown"` | Scroll down a page |
| `scroll_line_up` | `"ctrl+shift+up"` | Scroll up a line |
| `scroll_line_down` | `"ctrl+shift+down"` | Scroll down a line |
| `scroll_to_top` | `"shift+home"` | Go to the oldest line |
| `scroll_to_bottom` | `"shift+end"` | Go to the newest line |
| `increase_font_size` | `"ctrl+plus"`, `"ctrl+equal"` | Larger text in this window |
| `decrease_font_size` | `"ctrl+minus"` | Smaller text in this window |
| `reset_font_size` | `"ctrl+0"` | Back to the size in the config |
| `new_window` | `"ctrl+shift+n"` | Open another window in the same folder |
| `reload_config` | `"ctrl+shift+r"` | Read the config again |
| `toggle_fullscreen` | `"f11"` | Fill the screen, or stop doing so |
| `none` | | Remove a default |
| `text:...` | | Type the text after the colon. In TOML, `\r` is Enter and `\u001b` is Escape |

The scroll keys are left to the program while it uses the full screen, as less
and vim do.

A key is any number of modifiers (`ctrl`, `shift`, `alt`, `super`) and one key,
joined with `+`. The key is a character or one of these names:

up, down, left, right, home, end, pageup, pagedown, insert, delete, backspace,
enter, tab, escape, space, menu, copy, paste, f1, f2, f3, f4, f5, f6, f7, f8,
f9, f10, f11, f12, plus, minus, equal, comma, period.

## Themes

Built in are `cinder`, `cinder-light`, `gruvbox-dark`, `nord`,
`catppuccin-mocha` and `dracula`.

To make your own, create `themes/NAME.toml` in the config folder and set
`theme = "NAME"`. A file with the name of a built-in theme replaces it. Saving
the theme updates open windows right away.

```toml
foreground = "#e8dfd6"
background = "#171412"
cursor = "#ff8a4c"
cursor_text = "#171412"
selection_background = "#4a3b32"
selection_foreground = "#f7efe7"

[normal]
black = "#2a2522"
red = "#e5534b"
green = "#8fb573"
yellow = "#e8b45a"
blue = "#6c9fd4"
magenta = "#c58ac9"
cyan = "#6fb8b0"
white = "#cfc4b9"

[bright]
black = "#6b615a"
# and so on, with the same eight names

[indexed]
# Any of the 256 colours by number.
208 = "#ff8a4c"
```

Every colour is optional:

- `cursor` defaults to the foreground and `cursor_text` to the background.
- `selection_foreground` defaults to the text's own colour.
- `selection_background` defaults to a mix of foreground and background.
- All others default to the colour from the `cinder` theme.

Colours that a program sets itself stay as they are when the theme changes.
