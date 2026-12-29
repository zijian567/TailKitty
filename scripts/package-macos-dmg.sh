#!/usr/bin/env bash
# Wrap the existing signed universal app. Do not rebuild or modify a stapled app.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$ROOT/dist/TailKitty.app"
OUT="$ROOT/dist/TailKitty-macos-universal.dmg"
RESOURCES="$ROOT/scripts/dmg"
IDENTITY="${APPLE_SIGNING_IDENTITY:--}"

if [[ ! -x "$APP/Contents/MacOS/TailKitty" ]]; then
    echo "Build TailKitty.app first with scripts/package-macos-universal.sh --app-only" >&2
    exit 1
fi
codesign --verify --deep --strict --all-architectures "$APP"
for arch in arm64 x86_64; do
    lipo -verify_arch "$arch" "$APP/Contents/MacOS/TailKitty"
done
python3 -c 'import sys; sys.version_info >= (3, 11) or sys.exit("DMG packaging requires Python 3.11+ with pip")'

WORK="$(mktemp -d "$ROOT/dist/.tailkitty-dmg.XXXXXXXX")"
IMAGE="$WORK/TailKitty.dmg"
MOUNT="$WORK/volume"
mounted=false
cleanup() {
    # Never recursively remove a mount point if the system is still using it.
    if [[ "$mounted" == true ]]; then
        hdiutil detach "$MOUNT" -quiet || return
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

echo "==> Rendering the TailKitty installer and packaging the signed app..."
swift "$RESOURCES/background.swift" "$ROOT/assets/brand/logo.png" "$WORK"
python3 -m pip --disable-pip-version-check install --quiet --target "$WORK/tools" \
    --only-binary=:all: --ignore-installed --require-hashes -r "$RESOURCES/requirements.txt"
export PYTHONPATH="$WORK/tools"
export PYTHONNOUSERSITE=1
python3 -m dmgbuild -s "$RESOURCES/settings.py" -D "app=$APP" \
    -D "background=$WORK/install.tiff" TailKitty "$IMAGE"

if [[ "$IDENTITY" != "-" ]]; then
    codesign --force --timestamp --sign "$IDENTITY" "$IMAGE"
    codesign --verify --strict "$IMAGE"
fi

echo "==> Checking disk image, Finder layout, Applications link and app..."
hdiutil verify -quiet "$IMAGE"
hdiutil attach "$IMAGE" -readonly -nobrowse -noautoopen -mountpoint "$MOUNT" -quiet
mounted=true
[[ "$(readlink "$MOUNT/Applications")" == "/Applications" ]]
[[ -s "$MOUNT/.background.tiff" ]]
cmp "$MOUNT/.VolumeIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
diff -qr "$APP" "$MOUNT/TailKitty.app"
codesign --verify --deep --strict --all-architectures "$MOUNT/TailKitty.app"
python3 - "$MOUNT" <<'PY'
from pathlib import Path
import sys
from ds_store import DSStore

with DSStore.open(str(Path(sys.argv[1]) / ".DS_Store"), "r") as store:
    view = store["."]["icvp"]
    window = store["."]["bwsp"]
    left, right = (store[name]["Iloc"] for name in ("TailKitty.app", "Applications"))
    if not (view["backgroundType"] == 2 and view["backgroundImageAlias"]
            and not window["ShowToolbar"] and left[1] == right[1]
            and right[0] - left[0] > view["iconSize"]):
        sys.exit("Invalid Finder installer layout")
PY
hdiutil detach "$MOUNT" -quiet
mounted=false
mv -f "$IMAGE" "$OUT"
echo "==> Installer ready at $OUT"
