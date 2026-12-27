#!/bin/sh
# Installs a package on a clean Debian or Ubuntu system and checks that it
# works: test-deb.sh FILE.deb [VERSION]. Run it as root in a container.
set -eu
deb=$(realpath "$1")
export DEBIAN_FRONTEND=noninteractive
. /etc/os-release
step() { echo "--- $PRETTY_NAME: $*"; }

step "installing"
apt-get update -qq
apt-get install -y -qq --no-install-recommends "$deb" > /dev/null

step "version"
cinder --version
test -z "${2:-}" || cinder --version | grep -qF "cinder $2 "

step "files"
apt-get install -y -qq --no-install-recommends \
    desktop-file-utils groff-base libgl1-mesa-dri ncurses-bin xauth xvfb > /dev/null
desktop-file-validate /usr/share/applications/cinder.desktop
test -s /usr/share/icons/hicolor/scalable/apps/cinder.svg
infocmp -x xterm-cinder | grep -q Sync
# Container images leave out manuals, so look inside the package.
dpkg-deb --fsys-tarfile "$deb" | tar -xO ./usr/share/man/man1/cinder.1.gz | gzip -d > /tmp/cinder.1
nroff -mandoc /tmp/cinder.1 | grep -q "terminal emulator"

step "libraries"
if ldd /usr/bin/cinder | grep "not found"; then exit 1; fi

step "example configuration"
HOME=/tmp/home cinder --init-config
test -s /tmp/home/.config/cinder/config.toml

step "opening a window"
cat > /tmp/ask.sh <<'EOF'
stty raw -echo
printf '\033[6n'
answer=$(dd bs=1 count=6 2>/dev/null | tr -d '\033')
echo "$TERM $answer" > /tmp/answer
EOF
HOME=/tmp/home LIBGL_ALWAYS_SOFTWARE=1 timeout 60 \
    xvfb-run -a -s "-screen 0 800x600x24" cinder -e sh /tmp/ask.sh
cat /tmp/answer
test "$(cat /tmp/answer)" = "xterm-cinder [1;1R"

step "installing over itself, as an update does"
apt-get install -y -qq --reinstall "$deb" > /dev/null
cinder --version > /dev/null

step "removing"
apt-get remove -y -qq cinder > /dev/null
test ! -e /usr/bin/cinder
test -s /tmp/home/.config/cinder/config.toml
step "all good"
