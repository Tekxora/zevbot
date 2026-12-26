#!/usr/bin/env bash
# Checks the agent-browser commands that the broker's browser tool (ADR 0029) relies on,
# against a local test page. Uses its own throwaway session and profile: no bot profile,
# no sign-ins, no website other than 127.0.0.1. Prints every command and its output.
set -u
AB=${AB:-agent-browser}
WORK=$(mktemp -d /tmp/zevcheck.XXXXXX)
PORT=${PORT:-38517}
export AGENT_BROWSER_SESSION=zevcheck-$$
export AGENT_BROWSER_PROFILE="$WORK/profile"
export AGENT_BROWSER_SOCKET_DIR="$WORK/sock"
mkdir -p "$AGENT_BROWSER_SOCKET_DIR" "$WORK/site"
for chrome in /opt/google/chrome/chrome /usr/bin/google-chrome-stable; do
  [ -x "$chrome" ] && export AGENT_BROWSER_EXECUTABLE_PATH=$chrome && break
done

cat > "$WORK/site/index.html" <<'HTML'
<!doctype html><title>Zev check</title>
<div id=banner style="position:fixed;top:0;left:0;right:0;height:120px;background:#eee;z-index:9"><button onclick="this.parentNode.remove()">Accept cookies</button></div>
<button style="position:fixed;top:40px;left:400px" onclick="log('covered clicked')">Covered button</button>
<div style="margin-top:140px">
<button onclick="log('plain clicked')">Plain button</button>
<a href="file:///etc/hostname">Local file link</a>
<div contenteditable=true role=textbox aria-label="Write a caption" id=composer style="border:1px solid;min-height:40px"></div>
<input aria-label="Title" id=title>
<input type=password aria-label="Password">
<select aria-label="Visibility"><option value=private>Private</option><option value=public>Public</option></select>
<div role=checkbox aria-checked=false aria-label="Made for kids" tabindex=0 style="width:20px;height:20px;border:1px solid" onclick="this.setAttribute('aria-checked',this.getAttribute('aria-checked')!=='true');log('kids '+this.getAttribute('aria-checked'))"></div>
<label><input type=checkbox onchange="log('notify '+this.checked)">Notify subscribers</label>
<button onclick="document.getElementById('file').click()">Select files</button><input type=file id=file style="display:none" onchange="log('file '+this.files[0].name)">
<div id=host></div>
<iframe srcdoc="<button onclick=&quot;parent.log('iframe clicked')&quot;>Frame button</button>"></iframe>
<button onclick="if(confirm('Discard draft?'))log('confirmed')">Discard</button>
<div onmouseenter="document.getElementById('sub').hidden=false" style="padding:8px;border:1px solid"><button>Hover menu</button><div id=sub hidden><button onclick="log('menu item')">Menu item</button></div></div>
<button onclick="setTimeout(()=>log('Upload complete'),1500)">Start slow job</button>
<pre id=log></pre></div>
<script>function log(t){document.getElementById('log').textContent+=t+'\n'}
const r=document.getElementById('host').attachShadow({mode:'open'});
r.innerHTML='<button onclick="log(\'shadow clicked\')">Shadow button</button><input aria-label="Shadow input">';
document.getElementById('composer').addEventListener('input',()=>log('composer input'));</script>
HTML
head -c 4096 /dev/urandom > "$WORK/clip.mp4"

python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$WORK/site" >/dev/null 2>&1 &
SERVER=$!
cleanup() { "$AB" close >/dev/null 2>&1; kill "$SERVER" 2>/dev/null; rm -rf "$WORK"; }
trap cleanup EXIT
sleep 1

run() { echo; echo "\$ agent-browser $*"; "$AB" "$@" 2>&1 | head -c 6000; echo "[exit ${PIPESTATUS[0]}]"; }
batch() { echo; echo "\$ agent-browser batch <<< $1"; printf '%s' "$1" | "$AB" batch --bail --json --omit-command 2>&1 | head -c 3000; echo "[exit ${PIPESTATUS[1]}]"; }
# The ref of the first line in an interactive snapshot that contains $1.
ref() { "$AB" snapshot -i 2>/dev/null | grep -F -- "$1" | head -1 | grep -o 'ref=e[0-9]*' | cut -d= -f2; }

run --version
run open "http://127.0.0.1:$PORT/"
run snapshot -c
run snapshot -i
P=$(ref '"Plain button"'); C=$(ref '"Covered button"'); A=$(ref '"Accept cookies"')
echo "refs plain=$P covered=$C accept=$A"
echo "== get attr when the attribute is missing (click and type guards)"
run get attr "@$P" href
echo "== covered click must fail with a reason, then work after the banner is closed"
run click "@$C"
run click "@$A"
C=$(ref '"Covered button"'); run click "@$C"
run click "@$P"
echo "== link guard reads the href"
L=$(ref 'Local file link'); run get attr "@$L" href
echo "== fill in a rich editor (contenteditable), then the fallback"
E=$(ref 'Write a caption')
batch "[[\"fill\",\"@$E\",\"Hello caption #zev\"]]"
run get text "@$E"
batch "[[\"focus\",\"@$E\"],[\"keyboard\",\"inserttext\",\" + inserted\"]]"
run get text "@$E"
echo "== fill an input, password type read"
T=$(ref '"Title"'); W=$(ref '"Password"')
batch "[[\"fill\",\"@$T\",\"My short\"]]"
run get attr "@$T" type
run get attr "@$W" type
echo "== keyboard type into the focused field, and the password focus check"
run click "@$T"
batch "[[\"keyboard\",\"type\",\" v2\"]]"
run get value "@$T"
run eval "({password: document.activeElement?.type === 'password'})"
echo "== select, ARIA checkbox, native checkbox"
S=$(ref 'Visibility'); batch "[[\"select\",\"@$S\",\"Public\"]]"
K=$(ref 'Made for kids'); run click "@$K"
N=$(ref 'Notify subscribers'); run check "@$N"
echo "== upload into the hidden file input without a ref"
run upload "input[type=file]" "$WORK/clip.mp4"
echo "== shadow DOM and iframe controls"
SH=$(ref 'Shadow button'); echo "shadow ref=$SH"; [ -n "$SH" ] && run click "@$SH"
F=$(ref 'Frame button'); echo "frame ref=$F"; [ -n "$F" ] && run click "@$F"
echo "== confirm dialog"
D=$(ref '"Discard"'); run click "@$D"
run dialog status
run dialog accept
echo "== hover menu"
H=$(ref 'Hover menu'); echo "hover ref=$H"
[ -n "$H" ] && run hover "@$H"
M=$(ref 'Menu item'); echo "menu ref=$M"; [ -n "$M" ] && run click "@$M"
echo "== wait for text"
J=$(ref 'Start slow job'); run click "@$J"
batch '[["wait","--text","Upload complete"]]'
run wait 300
echo "== event log (what the page saw)"
run eval "document.getElementById('log').textContent"
echo "== reload, tabs"
run reload
run tab
