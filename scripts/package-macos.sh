#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

app_name="Beanstalkd GPUI"
executable="beanstalkd-gpui"
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
target=$(rustc -vV | sed -n 's/^host: //p')
output="$PWD/target/macos"

cargo build --locked --release --target "$target" --target-dir "$PWD/target"

scratch=$(mktemp -d "${TMPDIR:-/tmp}/beanstalkd-icon.XXXXXX")
trap 'rm -rf "$scratch"' EXIT
iconset="$scratch/AppIcon.iconset"
mkdir "$iconset"
sips -s format png assets/app-icon.svg --out "$scratch/app-icon.png" >/dev/null
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        pixels=$((size * scale))
        suffix=""
        if [[ "$scale" == 2 ]]; then
            suffix="@2x"
        fi
        sips -Z "$pixels" "$scratch/app-icon.png" \
            --out "$iconset/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done

bundle="$output/$app_name.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "target/$target/release/$executable" "$contents/MacOS/$executable"
iconutil -c icns "$iconset" -o "$contents/Resources/AppIcon.icns"

cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>io.github.godsarmy.beanstalkd-gpui</string>
    <key>CFBundleName</key>
    <string>$app_name</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>$executable</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon.icns</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

codesign --force --sign - "$bundle"
printf '%s\n' "$bundle"
