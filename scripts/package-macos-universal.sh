#!/usr/bin/env bash
set -euo pipefail

# TailKitty v2 — Universal macOS (.app) Native Packager (arm64 + x86_64)
# Use --app-only for local builds. By default, release builds produce:
#   dist/TailKitty.app
#   dist/TailKitty-macos-universal.dmg
#   dist/TailKitty-macos-universal.zip
#   dist/TailKitty-macos-universal.sha256

if [[ $# -gt 1 || ( $# -eq 1 && "${1:-}" != "--app-only" ) ]]; then
    echo "Usage: $0 [--app-only]" >&2
    exit 2
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RS_DIR="${ROOT_DIR}/pawcursor-rs"
DIST_DIR="${ROOT_DIR}/dist"
APP_DIR="${DIST_DIR}/TailKitty.app"
ZIP_PATH="${DIST_DIR}/TailKitty-macos-universal.zip"
DMG_PATH="${DIST_DIR}/TailKitty-macos-universal.dmg"
SHA_PATH="${DIST_DIR}/TailKitty-macos-universal.sha256"
VERSION="${PAWCURSOR_VERSION:-2.0.0}"
SIGN_IDENTITY="${APPLE_SIGNING_IDENTITY:--}"

export PATH="${PATH}:${HOME}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin"

echo "==> Building TailKitty Release for aarch64-apple-darwin..."
(cd "${RS_DIR}" && cargo build --release --target aarch64-apple-darwin -p paw-app)

echo "==> Building TailKitty Release for x86_64-apple-darwin..."
(cd "${RS_DIR}" && cargo build --release --target x86_64-apple-darwin -p paw-app)

ARM64_BIN="${RS_DIR}/target/aarch64-apple-darwin/release/paw-app"
X64_BIN="${RS_DIR}/target/x86_64-apple-darwin/release/paw-app"

rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"

echo "==> Creating Universal binary with lipo..."
lipo -create "${ARM64_BIN}" "${X64_BIN}" -output "${APP_DIR}/Contents/MacOS/TailKitty"
chmod +x "${APP_DIR}/Contents/MacOS/TailKitty"

echo "==> Generating AppIcon.icns from assets/icons/icon.png..."
ICON_WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${ICON_WORK_DIR}"' EXIT
TMP_ICONSET="${ICON_WORK_DIR}/AppIcon.iconset"
mkdir -p "${TMP_ICONSET}"
SRC_ICON="${ROOT_DIR}/assets/icons/icon.png"
for dim in pixelWidth pixelHeight; do
    if [[ "$(sips -g "$dim" "$SRC_ICON" | awk 'NR==2 {print $2}')" != "1024" ]]; then
        echo "Expected a 1024×1024 app icon. Regenerate assets using scripts/gen-icons.py." >&2
        exit 1
    fi
done
for sz in 16 32 128 256 512; do
    sips -z "${sz}" "${sz}" "${SRC_ICON}" --out "${TMP_ICONSET}/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "${sz2}" "${sz2}" "${SRC_ICON}" --out "${TMP_ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "${TMP_ICONSET}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"

cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleLocalizations</key>
    <array>
        <string>en</string>
        <string>zh-Hans</string>
    </array>
    <key>CFBundleDisplayName</key>
    <string>TailKitty</string>
    <key>CFBundleExecutable</key>
    <string>TailKitty</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>space.aimouse.pawcursor</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>TailKitty</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
</dict>
</plist>
EOF

# The interface is bilingual, but the product name is the same in every locale.
plutil -lint "${APP_DIR}/Contents/Info.plist"

echo "==> Signing ${APP_DIR} (identity: ${SIGN_IDENTITY})..."
if [[ "${SIGN_IDENTITY}" == "-" ]]; then
    codesign --force --deep --sign - "${APP_DIR}"
else
    codesign --force --deep --options runtime --timestamp --sign "${SIGN_IDENTITY}" "${APP_DIR}"
fi

echo "==> Verifying Universal binary and code signature..."
lipo -detailed_info "${APP_DIR}/Contents/MacOS/TailKitty"
file "${APP_DIR}/Contents/MacOS/TailKitty"
codesign --verify --deep --strict --all-architectures --verbose=2 "${APP_DIR}"

if [[ "${1:-}" == "--app-only" ]]; then
    echo "==> Local build ready at ${APP_DIR}"
    exit 0
fi

rm -f "${ZIP_PATH}" "${SHA_PATH}"
echo "==> Creating distributable archive ${ZIP_PATH}..."
ditto -c -k --sequesterRsrc --keepParent "${APP_DIR}" "${ZIP_PATH}"
"${ROOT_DIR}/scripts/package-macos-dmg.sh"

(
    cd "${DIST_DIR}"
    shasum -a 256 "TailKitty.app/Contents/MacOS/TailKitty" "TailKitty-macos-universal.zip" \
        "TailKitty-macos-universal.dmg" > "${SHA_PATH}"
)

echo "==> Exact bundle & signed Mach-O fat slice measurements:"
python3 - "${APP_DIR}" "${ZIP_PATH}" "${DMG_PATH}" "${ARM64_BIN}" "${X64_BIN}" <<'PY'
import os, struct, sys
app_dir, zip_path, dmg_path, arm_bin, x64_bin = sys.argv[1:6]
def dir_bytes(p):
    total = 0
    for root, _, files in os.walk(p):
        for fn in files:
            fp = os.path.join(root, fn)
            if not os.path.islink(fp):
                total += os.path.getsize(fp)
    return total
uni_path = os.path.join(app_dir, "Contents/MacOS/TailKitty")
app_b = dir_bytes(app_dir)
uni_b = os.path.getsize(uni_path)
zip_b = os.path.getsize(zip_path)
dmg_b = os.path.getsize(dmg_path)
arm_in_b = os.path.getsize(arm_bin)
x64_in_b = os.path.getsize(x64_bin)
print(f"input_arm64_bytes:      {arm_in_b} ({arm_in_b / 1048576:.6f} MiB)")
print(f"input_x86_64_bytes:     {x64_in_b} ({x64_in_b / 1048576:.6f} MiB)")
with open(uni_path, "rb") as f:
    magic, nfat = struct.unpack(">II", f.read(8))
    assert magic == 0xCAFEBABE, f"Expected FAT_MAGIC, got {magic:#x}"
    cpu_names = {0x0100000C: "arm64", 0x01000007: "x86_64"}
    for _ in range(nfat):
        cputype, cpusubtype, offset, size, align = struct.unpack(">IIIII", f.read(20))
        name = cpu_names.get(cputype, f"{cputype:#x}")
        print(f"signed_slice_{name}: offset={offset} bytes={size} ({size / 1048576:.16f} MiB)")
print(f"universal_binary_bytes: {uni_b} ({uni_b / 1048576:.16f} MiB)")
print(f"app_bundle_bytes:       {app_b} ({app_b / 1048576:.16f} MiB)")
print(f"zip_archive_bytes:      {zip_b} ({zip_b / 1048576:.16f} MiB)")
print(f"dmg_installer_bytes:    {dmg_b} ({dmg_b / 1048576:.16f} MiB)")
PY
cat "${SHA_PATH}"
