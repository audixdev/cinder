# Cinder

A fast, lightweight terminal emulator for Wayland and X11, written in Rust.

Early in development: the basic terminal works. Mouse selection, clipboard,
ligatures, video, config files and packages are still to come.

## Try it

With Nix:

    nix run github:audixdev/cinder

From a checkout:

    nix develop
    cargo run --release

Cinder picks Wayland or X11 by itself. Force one with `--backend wayland` or
`--backend x11`. See `cinder --help` for the other options.

## Development

    cargo test                 # tests
    cargo clippy --all-targets # lints
    nix flake check            # builds the package and runs the tests

`CINDER_TIMING=1 cinder` prints how long each startup step took.
`cargo run --release --example throughput FILE` measures parsing speed.
