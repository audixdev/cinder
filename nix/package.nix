{
  lib,
  installShellFiles,
  ncurses,
  rustPlatform,
  pkg-config,
  fontconfig,
  libGL,
  libx11,
  libxcb,
  libxcursor,
  libxi,
  libxkbcommon,
  wayland,
  rev ? "unknown",
}:

let
  # winit and glutin dlopen these, so they must be on the binary's rpath.
  runtimeLibs = [
    libGL
    libx11
    libxcb
    libxcursor
    libxi
    libxkbcommon
    wayland
  ];
in
rustPlatform.buildRustPackage {
  pname = "cinder";
  version = (lib.importTOML ../Cargo.toml).package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.lock
      ../Cargo.toml
      ../build.rs
      ../assets
      ../branding/icon.svg
      ../docs/config.md
      ../src
      ../themes
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [
    installShellFiles
    ncurses
    pkg-config
  ];
  buildInputs = [ fontconfig ];

  env.CINDER_GIT_REV = rev;

  postInstall = ''
    installManPage assets/cinder.1
    install -Dm644 assets/cinder.desktop -t $out/share/applications
    install -Dm644 branding/icon.svg $out/share/icons/hicolor/scalable/apps/cinder.svg
    mkdir -p $out/share/terminfo
    tic -x -o $out/share/terminfo assets/cinder.terminfo
  '';

  # An rpath instead of a wrapper: LD_LIBRARY_PATH would leak into the shell.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibs} $out/bin/cinder
  '';

  passthru = { inherit runtimeLibs; };

  meta = {
    description = "Fast, lightweight terminal emulator that plays video";
    homepage = "https://github.com/audixdev/cinder";
    license = lib.licenses.mit;
    mainProgram = "cinder";
    platforms = lib.platforms.linux;
  };
}
