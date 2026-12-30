#!/bin/bash
# Installs ZevBot on a server of your own, such as a VPS. Ubuntu 24.04 or newer, x86_64.
#
#   sudo bash install-server.sh bots.example.com     with a domain that already points here
#   sudo bash install-server.sh                      without one; you reach it through SSH
#
# Run it again at any time to repair or update an installation: your settings, bots and data stay.
# It adds one Linux user, one service and, only when no web server is there, Caddy. Other websites
# on the server are not touched. docs/install-vps.md explains every step.
set -euo pipefail

domain=${1:-}
user=${ZEVBOT_USER:-zevbot}
from=${ZEVBOT_SOURCE:-https://github.com/Tekxora/zevbot.git}
runtime=/opt/zev-runtime
node=v22                 # the newest release of this line
# The versions ZevBot was tested with. Empty: the newest.
claude=${CLAUDE_VERSION-2.1.354}
codex=${CODEX_VERSION-0.171.0}
pi=${PI_VERSION-0.85.1}

say() { printf '\n== %s\n' "$*"; }
stop() { printf '\n%s\n' "$*" >&2; exit 1; }
as_user() { su - "$user" -s /bin/bash -c "$*"; }

[ "$(id -u)" = 0 ] || stop "Run this as root: put sudo in front."
. /etc/os-release
[ "${ID:-}" = ubuntu ] && [ "$(printf '%s\n24.04\n' "$VERSION_ID" | sort -V | head -1)" = 24.04 ] || stop "This script needs Ubuntu 24.04 or newer. This server has $PRETTY_NAME."
[ "$(uname -m)" = x86_64 ] || stop "This script needs an x86_64 server."
case "$domain" in *[!a-zA-Z0-9.-]*) stop "Give only the domain, such as bots.example.com." ;; esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

say "Basic programs"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq git curl ca-certificates xz-utils openssl build-essential pkg-config bubblewrap >/dev/null

id "$user" >/dev/null 2>&1 || useradd --create-home --shell /bin/bash "$user"
home=$(getent passwd "$user" | cut -d: -f6)
source=$home/zevbot

say "ZevBot's source"
if [ -d "$source/.git" ]; then
  as_user "cd zevbot && git pull -q --ff-only" || echo "The source was left as it is: it has changes of your own."
else
  as_user "git clone -q '$from' zevbot"
fi

if [ "${ZEVBOT_COMPUTER:-on}" != off ]; then
  say "The bots' computer: screens, browser, documents (several minutes)"
  "$source/deploy/install-computer.sh" "$user"
fi

say "The AI programs: Claude Code, Codex, Pi and Google Antigravity"
mkdir -p "$runtime"
if [ ! -x "$runtime/bin/node" ]; then
  (
    cd "$work"
    site=https://nodejs.org/dist/latest-$node.x
    curl -fsSL "$site/SHASUMS256.txt" | grep -- '-linux-x64.tar.xz$' > sums
    curl -fsSLO "$site/$(awk '{print $2}' sums)"
    sha256sum -c --quiet sums
    tar -xJf node-*.tar.xz -C "$runtime" --strip-components=1
  )
fi
(
  export PATH="$runtime/bin:$PATH"
  npm install --prefix "$runtime" --no-fund --no-audit --loglevel=error \
    "@anthropic-ai/claude-code@${claude:-latest}" "@openai/codex@${codex:-latest}" "@earendil-works/pi-coding-agent@${pi:-latest}"
)
chmod -R a+rX "$runtime"
# In a system folder: the bots' sandbox does not see home folders.
# Google's installer gets a home folder of its own, and the program is then moved to its place.
mkdir "$work/agy"
curl -fsSL https://antigravity.google/cli/install.sh -o "$work/agy.sh" &&
  HOME=$work/agy bash "$work/agy.sh" --dir "$work/agy/bin" </dev/null >/dev/null || true
agy=$(find "$work/agy" -type f -name agy -size +1M | head -1)
if [ -n "$agy" ]; then
  install -m 755 "$agy" /usr/local/bin/.agy.new
  mv -f /usr/local/bin/.agy.new /usr/local/bin/agy
else
  echo "Google Antigravity was not installed. Everything else works without it."
fi

say "Building ZevBot (5 to 20 minutes)"
as_user 'test -x .cargo/bin/cargo || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null'
as_user 'cd zevbot && ~/.cargo/bin/cargo build --release --quiet'
# The root executor shares the owner guard with botd. Install the new binary on
# every update. Restart it only when its service is already running.
install -o root -g root -m 0755 "$source/target/release/zev-rootd" /usr/local/sbin/zev-rootd
if systemctl is-active --quiet zev-rootd || systemctl is-enabled --quiet zev-rootd; then
  systemctl restart zev-rootd
fi

say "Settings"
settings=$source/.env
set_line() { # name value
  if grep -q "^$1=" "$settings"; then sed -i "s|^$1=.*|$1=$2|" "$settings"; else printf '%s=%s\n' "$1" "$2" >> "$settings"; fi
}
if [ ! -f "$settings" ]; then
  install -m 600 -o "$user" -g "$user" "$source/.env.example" "$settings"
  set_line AUTH_PASSWORD "$(openssl rand -hex 12)"
  set_line DATA_DIR "$home/data"
  set_line WORKSPACE_DIR "$home/workspace"
  set_line TZ "$(timedatectl show -p Timezone --value 2>/dev/null || echo UTC)"
fi
if [ -n "$domain" ]; then
  set_line ZEV_OWNER_ORIGIN "https://$domain"
  set_line ZEV_OWNER_LOGIN on
fi
install -d -m 700 -o "$user" -g "$user" "$home/data" "$home/workspace"
port=$(sed -n 's/^PORT=//p' "$settings" | tail -1); port=${port:-3000}

say "The service"
cat > /etc/systemd/system/zevbot.service <<UNIT
[Unit]
Description=ZevBot
After=network-online.target
Wants=network-online.target

[Service]
User=$user
Group=$user
WorkingDirectory=$source
EnvironmentFile=$settings
Environment=HOME=$home
Environment=PATH=$runtime/node_modules/.bin:$runtime/bin:$home/.cargo/bin:/usr/local/bin:/usr/bin:/bin
ExecStart=$source/target/release/botd
Restart=always
RestartSec=3
UMask=0077
NoNewPrivileges=true
TasksMax=4096
Delegate=yes
OOMPolicy=continue
TimeoutStopSec=70

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable -q zevbot
systemctl restart zevbot
for _ in $(seq 30); do curl -fsS "http://127.0.0.1:$port/healthz" >/dev/null 2>&1 && break; sleep 1; done
curl -fsS "http://127.0.0.1:$port/healthz" >/dev/null || stop "ZevBot did not start. See: journalctl -u zevbot -n 50"

if [ -n "$domain" ]; then
  say "https for $domain"
  busy=$(ss -Hltnp '( sport = :80 or sport = :443 )' | grep -v '"caddy"' || true)
  if [ -n "$busy" ]; then
    echo "Another web server already runs here, so nothing was changed in it."
    echo "Add $domain to it yourself: docs/install-vps.md, \"Beside other websites\"."
  else
    apt-get install -y -qq caddy >/dev/null
    cat > /etc/caddy/zevbot.caddy <<CADDY
$domain {
	@screen path_regexp port ^/screen/(69\d\d)/
	handle @screen {
		forward_auth 127.0.0.1:$port {
			uri /api/auth/check
		}
		uri strip_prefix /screen/{re.port.1}
		reverse_proxy 127.0.0.1:{re.port.1}
	}
	handle {
		reverse_proxy 127.0.0.1:$port {
			header_up X-Real-IP {remote_host}
			flush_interval -1
		}
	}
}
CADDY
    # The page Caddy ships with goes; a Caddyfile of your own stays and gets one line.
    grep -qs '^\s*root \* /usr/share/caddy' /etc/caddy/Caddyfile && cp /etc/caddy/Caddyfile /etc/caddy/Caddyfile.shipped && : > /etc/caddy/Caddyfile
    grep -qs '^import /etc/caddy/zevbot.caddy' /etc/caddy/Caddyfile || echo 'import /etc/caddy/zevbot.caddy' >> /etc/caddy/Caddyfile
    caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null 2>&1 || stop "Caddy does not accept its settings. See: caddy validate --config /etc/caddy/Caddyfile"
    systemctl enable -q caddy
    systemctl reload-or-restart caddy
  fi
fi

say "ZevBot runs"
if [ -n "$domain" ]; then echo "Open:      https://$domain"
else
  echo "On your own computer, run:  ssh -N -L $port:127.0.0.1:$port <you>@<this server>"
  echo "and open:  http://127.0.0.1:$port"
fi
echo "User name: $(sed -n 's/^AUTH_USERNAME=//p' "$settings")"
echo "Password:  the AUTH_PASSWORD line in $settings"
echo "           sudo grep AUTH_PASSWORD $settings"
echo "Then connect an AI account under Settings, AI connections."
