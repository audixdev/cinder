<p align="center">
  <img src="branding/banner.svg" alt="Cinder" width="820">
</p>

<p align="center">
  A fast, lightweight terminal emulator for Linux that plays video.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#update">Update</a> ·
  <a href="docs/config.md">Configure</a> ·
  <a href="#video">Video</a> ·
  <a href="#speed">Speed</a> ·
  <a href="#build-from-source">Build</a>
</p>

<p align="center">
  <img src="branding/screenshot.png" alt="Cinder showing an image, ligatures, emoji, text styles and colours" width="820">
</p>

## Features

- **Wayland and X11.** Cinder picks the right one by itself, or use
  `--backend wayland` or `--backend x11`.
- **Text done well.** True colour, ligatures, colour emoji including flags and
  families, curly underlines, and borders without gaps.
- **Images and video** with the kitty graphics protocol, including shared memory.
- **Everyday comforts.** Scrollback, mouse selection, copy and paste, clickable
  links, and text that rewraps when you resize.
- **Live configuration.** Save the file and every window updates. A mistake shows
  a clear message and keeps your last working settings.
- **Themes**, see-through windows and background images.
- **No toolkit, no web view.** Rust and OpenGL.

## Install

### NixOS

Add Cinder to your system flake and enable the module:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    cinder = {
      url = "github:audixdev/cinder";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, cinder, ... }: {
    nixosConfigurations.HOSTNAME = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        cinder.nixosModules.default
        { programs.cinder.enable = true; }
      ];
    };
  };
}
```

Then run `sudo nixos-rebuild switch --flake .`

To try it first without installing:

```sh
nix run github:audixdev/cinder
```

There is also an overlay, `cinder.overlays.default`, which adds `pkgs.cinder`.

### Debian and Ubuntu

For Debian 13 and Ubuntu 22.04, 24.04 and 26.04, on x86_64 (`amd64`) and
aarch64 (`arm64`).

Download the `.deb` for your computer from the
[releases page](https://github.com/audixdev/cinder/releases) and install it:

```sh
sudo apt install ./cinder_*.deb
```

This also adds Cinder to your applications menu and installs its manual,
`man cinder`.

## Update

**NixOS:** in the folder with your system flake,

```sh
nix flake update cinder
sudo nixos-rebuild switch --flake .
```

**Debian and Ubuntu:** download the new `.deb` and install it the same way:

```sh
sudo apt install ./cinder_*.deb
```

Your configuration is never touched. `cinder --version` shows the version and
git revision you have.

## Use

Cinder needs no configuration. These are the keys worth knowing:

| Keys | |
|---|---|
| Ctrl+Shift+C / V | Copy / paste |
| Shift+PageUp / PageDown | Scroll |
| Ctrl+Plus / Minus / 0 | Text size |
| Ctrl+Shift+N | New window in the same folder |
| Ctrl+click | Open a link |
| F11 | Full screen |

Hold Shift to select text in programs that use the mouse, such as vim or htop.

To change things, start from a commented example:

```sh
cinder --init-config
```

It writes to `~/.config/cinder/` and never overwrites a file. Every option, key
and theme is described in **[docs/config.md](docs/config.md)**.

### SSH

Cinder sets `TERM` to `xterm-cinder`, which other machines don't know yet. Copy
the description over once for each machine:

```sh
infocmp -x xterm-cinder | ssh SERVER -- tic -x -
```

## Video

```sh
mpv --vo=kitty --vo-kitty-use-shm=yes video.mp4
```

The video stays inside the window's text area and is gone when mpv quits. To
make it mpv's default inside Cinder, put `vo=kitty` and `vo-kitty-use-shm=yes`
in a profile in `~/.config/mpv/mpv.conf`.

| Video | Dropped frames | CPU, Cinder | CPU, mpv |
|---|---|---|---|
| 720p, 30 fps | 0 | 9% | 102% |
| 720p, 60 fps | 0 | 18% | 167% |
| 1080p, 30 fps | 0 | 16% | 195% |
| 1080p, 60 fps | 0 | 35% | 309% |

CPU is a share of one core. About nine seconds of H.264 test pattern with noise,
which is harder to decode than most films, shown at its own size. mpv does the
decoding and scaling on the CPU here, so most of the work is on its side.

## Speed

| | |
|---|---|
| Start to first frame | 84 ms |
| Memory when idle | 33 MB of its own, 56 MB with its share of libraries |
| Memory with 10,000 lines of scrollback | 52 MB of its own |
| CPU when idle | none |
| Plain text | 107 MB/s |
| Coloured text | 105 MB/s |
| Unicode text | 74 MB/s |

Both tables were measured on a Ryzen 7 5800H with its built-in Radeon graphics,
in a headless Wayland session. To measure on yours, set `CINDER_TIMING=1` for
the steps of starting up, or `CINDER_STATS=1` for drawing statistics on exit.

## Good to know

- Arabic and Hebrew are shown letter by letter, left to right.
- Of the kitty graphics protocol, animations, Unicode placeholders and
  placements relative to other images are not supported. The kitty *keyboard*
  protocol isn't either.
- Images and video don't show inside tmux.
- OpenGL 3.3 or OpenGL ES 3.0 is required.

## Build from source

**With Nix:**

```sh
nix build            # the package, in ./result
nix flake check      # all tests, including real windows on Wayland and X11
nix develop          # a shell with everything needed for cargo
```

**On Debian and Ubuntu**, with [Rust](https://rustup.rs) 1.88 or newer:

```sh
sudo apt install build-essential git libfontconfig-dev ncurses-bin pkg-config
cargo build --release      # target/release/cinder
```

To make a `.deb`, which ends up in `target/debian/`:

```sh
cargo install cargo-deb --locked
packaging/build-deb.sh
```

A package works on the release it was built on and newer ones.

### Releasing

Set the version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit,
and push a tag with the same version, such as `v0.2.0`. GitHub Actions builds the
packages, tests them on every supported distribution and attaches them to a
**draft** release for you to publish. Its notes list every commit since the previous
version.

## Licence

[MIT](LICENSE). The artwork is in [branding/](branding/README.md).
