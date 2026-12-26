#!/bin/bash
# Prepares a new Colab machine for renders: the GPU for Chrome (EGL, Vulkan), a Chrome that always
# uses it, the fonts of the bots' own computer, and Blender on first use.
set -e
export DEBIAN_FRONTEND=noninteractive
mkdir -p /etc/vulkan/icd.d /usr/share/glvnd/egl_vendor.d /opt/zev-runtime/bin /opt/zev /outputs /workspace
echo /usr/lib64-nvidia > /etc/ld.so.conf.d/zz-nvidia.conf
ldconfig 2>/dev/null
echo '{"file_format_version":"1.0.0","ICD":{"library_path":"libEGL_nvidia.so.0"}}' > /usr/share/glvnd/egl_vendor.d/10_nvidia.json
echo '{"file_format_version":"1.0.0","ICD":{"library_path":"libGLX_nvidia.so.0","api_version":"1.4.0"}}' > /etc/vulkan/icd.d/nvidia_icd.json
for b in node npm npx; do ln -sf "$(command -v $b)" /opt/zev-runtime/bin/$b; done

# Every Chrome starts through this: software drawing off, the GPU on.
cat > /opt/zev/chrome.sh <<'X'
#!/bin/bash
real=REAL
[ "$real" = REAL ] && real="$(readlink -f "$0").real"
args=()
for a in "$@"; do
  case "$a" in
    --use-gl=*|--use-angle=*|--disable-gpu|--enable-unsafe-swiftshader|--use-vulkan=*|--disable-software-rasterizer) ;;
    *) args+=("$a") ;;
  esac
done
exec "$real" --no-sandbox --use-gl=angle --use-angle=gl-egl --ignore-gpu-blocklist --enable-gpu-rasterization "${args[@]}"
X
chmod +x /opt/zev/chrome.sh
# Puts that start in front of every Chrome found in a folder.
cat > /usr/local/bin/zev-gpu-chrome <<'X'
#!/bin/bash
find "$@" -type f \( -name chrome-headless-shell -o -name headless_shell -o -name chrome \) -size +20M 2>/dev/null | while read -r f; do
  mv "$f" "$f.real" && cp /opt/zev/chrome.sh "$f" && touch -r "$f.real" "$f"
done
X
# Blender comes from its own site the first time a job calls it, and draws with the GPU.
cat > /usr/local/bin/blender <<'X'
#!/bin/bash
set -e
d=/opt/zev/blender
if [ ! -x $d/blender ]; then
  exec 9> /opt/zev/blender.lock; flock 9
  if [ ! -x $d/blender ]; then
    echo "Getting Blender" >&2
    apt-get install -y -qq libxi6 libxkbcommon0 libxxf86vm1 libxfixes3 libsm6 libgl1 libegl1 xz-utils > /dev/null 2>&1 || true
    mkdir -p $d.new && curl -fsSL https://download.blender.org/release/Blender4.2/blender-4.2.9-linux-x64.tar.xz | tar -xJ -C $d.new --strip-components=1
    mv $d.new $d
  fi
  flock -u 9; exec 9>&-
fi
case " $* " in *" -- "*) exec $d/blender "$@" --cycles-device OPTIX ;; *) exec $d/blender "$@" -- --cycles-device OPTIX ;; esac
X
chmod +x /usr/local/bin/zev-gpu-chrome /usr/local/bin/blender

mkdir -p /opt/zev/pw && cd /opt/zev/pw
apt-get update -qq > /dev/null 2>&1 || true
(
  echo '{"private":true}' > package.json
  npm i --silent --no-audit --no-fund playwright-core > /dev/null
  PLAYWRIGHT_BROWSERS_PATH=/opt/zev/browsers npx playwright-core install chromium-headless-shell > /dev/null
) &
chrome=$!
npx --yes playwright-core install-deps chromium-headless-shell > /dev/null 2>&1 || true
apt-get install -y -qq fonts-dejavu-core fonts-freefont-ttf fonts-lato fonts-liberation fonts-noto-core fonts-noto-color-emoji fonts-noto-mono fonts-urw-base35 > /dev/null 2>&1 || echo "Some fonts are missing"
wait $chrome
zev-gpu-chrome /opt/zev/browsers
exe=$(find /opt/zev/browsers -type f \( -name chrome-headless-shell -o -name headless_shell \) | head -1)
[ -x "$exe" ] || { echo "Chrome is missing"; exit 1; }
for n in google-chrome google-chrome-stable chromium chromium-browser; do
  printf '#!/bin/bash\nexec "%s" "$@"\n' "$exe" > /usr/bin/$n
  chmod +x /usr/bin/$n
done
echo READY
