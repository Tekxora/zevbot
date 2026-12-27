#!/bin/sh
# Gives the bots a computer: what they need for a screen, a browser, desktop apps and documents.
#
#   sudo deploy/install-computer.sh <user>      <user> is the account botd runs as
#
# For Ubuntu 24.04 or newer on x86_64. Run it again at any time to update: every step replaces
# what an earlier run left. botd looks for these programs when it starts and then offers screens.
set -eu

owner=${1:-}
[ -n "$owner" ] || { echo "Which user runs botd? Usage: $0 <user>" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "This script needs root. Put sudo in front." >&2; exit 2; }
id "$owner" >/dev/null

browser_tool=v0.45.1    # agent-browser: needs its console, errors and network commands (ADR 0031)
desktop_tool=v1.3.1     # agent-desktop
viewer=0.3.5            # voxl
skills=/opt/computer/share/agent-browser-skills
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

say() { printf '\n-- %s\n' "$*"; }
packages() { DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "$@" >/dev/null; }
# A program may be running while it is replaced, so the new one is put beside it and moved over it.
program() { install -m 755 "$1" "/usr/local/bin/.$2.new"; mv -f "/usr/local/bin/.$2.new" "/usr/local/bin/$2"; }
# Lets one program make user namespaces, which newer Ubuntu releases refuse by default.
allow_sandbox() {
  profile=/etc/apparmor.d/$1
  printf '%s\n' 'abi <abi/4.0>,' 'include <tunables/global>' \
    "profile $1 $2 flags=(unconfined) {" '  userns,' "  include if exists <local/$1>" '}' > "$profile"
  apparmor_parser -r "$profile"
}

screens() {
  say "Screens, sound and video, and the tools to build with"
  packages xvfb openbox x11-utils dbus-x11 at-spi2-core
  packages fonts-noto-core fonts-noto-color-emoji fonts-dejavu-core
  packages git curl ripgrep ffmpeg esbuild bubblewrap earlyoom
  packages build-essential pkg-config clang libx264-dev libyuv-dev libopus-dev
  allow_sandbox zev-bwrap /usr/bin/bwrap     # each bot's own box, with ZEV_ENFORCE_ACTIONS=on
}

browser() {
  say "The browser and the tool that drives it ($browser_tool)"
  from=https://github.com/vercel-labs/agent-browser
  curl -fsSL "$from/releases/download/$browser_tool/agent-browser-linux-x64" -o "$work/agent-browser"
  program "$work/agent-browser" agent-browser
  # As root for the libraries a browser needs, then as the bots' user for a Chrome of their own.
  agent-browser install --with-deps >/dev/null
  rm -rf /root/.agent-browser
  su - "$owner" -c 'agent-browser install' >/dev/null
  allow_sandbox agent-browser-chrome '/home/*/.agent-browser/browsers/*/chrome'

  # Its guides for agents are only in the source, at the same version.
  git -c advice.detachedHead=false clone -q --depth 1 --filter=blob:none --sparse -b "$browser_tool" "$from.git" "$work/source"
  git -C "$work/source" sparse-checkout set skill-data
  mkdir -p "${skills%/*}"
  rm -rf "$skills"
  cp -r "$work/source/skill-data" "$skills"

  # Google turns sign-ins from a test build of Chrome away, so botd prefers the real one. A browser
  # that is open now goes on with its old version until it is next started.
  curl -fsSL https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb -o "$work/chrome.deb"
  chmod 755 "$work"; chmod 644 "$work/chrome.deb"
  packages "$work/chrome.deb"
  /opt/google/chrome/chrome --version || true
}

documents() {
  say "Documents: PDF, Word, Excel, charts, and reading the web as text"
  packages pandoc poppler-utils libreoffice-writer libreoffice-calc
  packages python3-pandas python3-matplotlib python3-pil python3-bs4 python3-lxml python3-markdown
  packages python3-docx python3-openpyxl python3-xlsxwriter python3-reportlab python3-pypdf2
  install -D -m 755 "$here/runtime-bin/webread" /opt/zev-runtime/bin/webread
}

desktop() {
  say "Desktop apps ($desktop_tool)"
  curl -fsSL "https://github.com/vercel-labs/agent-desktop/releases/download/$desktop_tool/agent-desktop-$desktop_tool-x86_64-unknown-linux-gnu.tar.gz" | tar -xz -C "$work"
  for name in agent-desktop agent-desktop-linux-clipboard-owner; do program "$work/$name" "$name"; done
}

live_view() {
  say "The live view ($viewer); it is built here, which takes a few minutes"
  case "$(voxl --version 2>/dev/null || true)" in *"$viewer"*) return 0 ;; esac
  if ! command -v cargo >/dev/null; then
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
    . "$HOME/.cargo/env"
  fi
  cargo install -q --locked --root /usr/local --no-default-features --version "$viewer" voxl-server
}

# Browsers are what fills a small server's memory. Swap gives it room, and when that is not enough,
# earlyoom ends a browser and never botd, your way in, or the websites and databases beside it.
memory() {
  say "Room in memory"
  swap=/swapfile
  if ! swapon --show=NAME --noheadings | grep -qx "$swap"; then
    fallocate -l 4G "$swap"
    chmod 600 "$swap"
    mkswap -q "$swap"
    swapon "$swap"
  fi
  grep -q "^$swap " /etc/fstab || echo "$swap none swap sw 0 0" >> /etc/fstab
  cat > /etc/default/earlyoom <<'CONF'
EARLYOOM_ARGS="-r 0 -m 5 -s 50 --prefer (^|/)(chrome)$ --avoid (^|/)(botd|sshd|caddy|nginx|apache2|httpd|php-fpm.*|node|mysqld|mariadbd|postgres|systemd)$"
CONF
  systemctl enable -q earlyoom
  systemctl restart earlyoom
}

apt-get update -qq
screens
browser
documents
desktop
live_view
memory

say "The computer is ready"
cat <<NEXT
1. Put this line in botd's environment:  AGENT_BROWSER_SKILLS_DIR=$skills
2. Restart botd. Its log then says "Screens: on."
NEXT
