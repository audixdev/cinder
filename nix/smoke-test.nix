# Opens a real window on both display systems, with software rendering, and has
# a program inside ask the terminal a question.
{
  cage,
  cinder,
  dejavu_fonts,
  makeFontsConf,
  mesa,
  runCommand,
  xorg-server,
}:

runCommand "cinder-smoke-test"
  {
    nativeBuildInputs = [
      cage
      cinder
      xorg-server
    ];
    FONTCONFIG_FILE = makeFontsConf { fontDirectories = [ dejavu_fonts ]; };
    __EGL_VENDOR_LIBRARY_FILENAMES = "${mesa}/share/glvnd/egl_vendor.d/50_mesa.json";
    LIBGL_DRIVERS_PATH = "${mesa}/lib/dri";
    GBM_BACKENDS_PATH = "${mesa}/lib/gbm";
    LIBGL_ALWAYS_SOFTWARE = "1";
  }
  ''
    export HOME=$PWD XDG_RUNTIME_DIR=$PWD/run
    mkdir -m 700 run
    mkdir -p $out

    cat > ask.sh <<'EOF'
    stty raw -echo
    printf '\033[6n'
    answer=$(dd bs=1 count=6 2>/dev/null | tr -d '\033')
    echo "$TERM $answer" > "$1"
    EOF

    check() {
      echo "$1: $(cat $out/$1)"
      test "$(cat $out/$1)" = "xterm-cinder [1;1R"
    }

    Xvfb :7 -screen 0 800x600x24 &
    for _ in $(seq 100); do test -e /tmp/.X11-unix/X7 && break; sleep 0.1; done
    DISPLAY=:7 timeout 60 cinder -e sh ask.sh $out/x11
    check x11

    WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
      timeout 60 cage -- cinder --backend wayland -e sh ask.sh $out/wayland
    check wayland
  ''
