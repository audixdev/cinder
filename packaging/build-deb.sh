#!/bin/sh
# Builds target/debian/cinder_VERSION_ARCH.deb. Needs the packages listed in the
# README, Rust and cargo-deb. A package works on the distribution it was built
# on and later ones, so releases are built on the oldest that is supported.
set -eu
cd "$(dirname "$0")/.."

export CARGO_TARGET_DIR=target
cargo build --release --locked
mkdir -p target/package/terminfo
tic -x -o target/package/terminfo assets/cinder.terminfo
gzip -9nc assets/cinder.1 > target/package/cinder.1.gz
cargo deb --no-build --locked
