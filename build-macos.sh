#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
root="$PWD"
arch="$(uname -m)"
case "$(uname -s)/$arch" in
    Darwin/arm64|Darwin/x86_64) ;;
    *) echo "Run this build on a Mac with native Rust and Xcode." >&2; exit 1 ;;
esac
export MACOSX_DEPLOYMENT_TARGET=15.0
target="${CARGO_TARGET_DIR:-$root/work/rust-target}"
output="$root/out/macos"
archive="$output/Endling-Launcher-macos-$arch.zip"

pwsh -NoLogo -NoProfile -File tools/sync-theseus.ps1
cargo build --locked --release --manifest-path rust/Cargo.toml --target-dir "$target"
lipo "$target/release/endling-launcher" -verify_arch "$arch"

mkdir -p "$output"
stage="$(mktemp -d "$output/.bundle.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
app="$stage/Endling Launcher.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$target/release/endling-launcher" "$app/Contents/MacOS/endling-launcher"
cp tools/macos/Info.plist "$app/Contents/Info.plist"
version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' rust/Cargo.toml)"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" "$app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $version" "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

iconset="$stage/Endling.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/icon-32.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$((size * 2))" "$((size * 2))" assets/icon-32.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Endling.icns"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
status=0
"$app/Contents/MacOS/endling-launcher" --endling-microsoft-window invalid || status=$?
if [[ "$status" != 2 ]]; then
    echo "The packaged launcher failed its startup check (exit $status)." >&2
    exit 1
fi
ditto -c -k --keepParent "$app" "$stage/bundle.zip"
mv -f "$stage/bundle.zip" "$archive"
printf '%s\n' "$archive"
