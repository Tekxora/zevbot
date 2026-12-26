#!/usr/bin/env bash
# Reject unsigned APKs, signing-key changes, wrong package IDs and stale build numbers.
set -euo pipefail
apk=${1:?Expected APK path}
code=${2:?Expected build number}
[[ "$code" =~ ^[0-9]+$ ]]
certs=$(apksigner verify --print-certs "$apk" 2>&1)
signer=$(printf '%s\n' "$certs" | sed -nE 's/.*SHA-?256[[:space:]]+digest:[[:space:]]*([0-9a-fA-F:]+).*/\1/Ip' | head -n1 | tr -d '[:space:]:' | tr 'A-F' 'a-f')
expected=$(printf '%s' "${ZEV_ANDROID_CERT_SHA256:?Missing signing fingerprint}" | tr -d '[:space:]:' | tr 'A-F' 'a-f')
[[ "$signer" =~ ^[a-f0-9]{64}$ && "$signer" == "$expected" ]] || {
  echo "Unexpected Android signing certificate (apk=$signer expected=$expected)" >&2
  printf '%s\n' "$certs" >&2
  exit 1
}
if command -v aapt2 >/dev/null 2>&1; then
  package=$(aapt2 dump badging "$apk" | sed -n '1p')
else
  package=$(aapt dump badging "$apk" | sed -n '1p')
fi
[[ "$package" == "package: name='com.zevbot.app.stable' versionCode='$code' "* ]] || {
  echo "Unexpected Android package or version code ($package)" >&2
  exit 1
}
echo "Verified stable APK build $code"
