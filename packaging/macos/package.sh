#!/usr/bin/env bash
set -euo pipefail

version=$1
platform=$2
binaries=$(cd -- "$3" && pwd)
notices=$(cd -- "$4" && pwd)
mkdir -p "$5"
output=$(cd -- "$5" && pwd)
repo=$(cd -- "$(dirname -- "$0")/../.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

app="$stage/SearchWiz.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$binaries/searchwiz" "$binaries/searchwiz-cli" "$binaries/srw" "$contents/MacOS/"
# Preserve paths in existing launch agents, links and scripts.
ln -s searchwiz "$contents/MacOS/findwiz"
ln -s searchwiz-cli "$contents/MacOS/findwiz-cli"
ln -s srw "$contents/MacOS/fwz"
install -m 644 "$repo/assets/searchwiz.icns" "$contents/Resources/SearchWiz.icns"
install -m 644 "$repo/LICENSE" "$repo/NOTICE" "$notices/THIRD-PARTY-NOTICES.txt" "$notices/COPYRIGHT-library.html" "$contents/Resources/"

python3 - "$contents/Info.plist" "$version" <<'PY'
import plistlib
import sys

with open(sys.argv[1], "wb") as file:
    plistlib.dump({
        "CFBundleName": "SearchWiz",
        "CFBundleDisplayName": "SearchWiz",
        "CFBundleExecutable": "searchwiz",
        "CFBundleIconFile": "SearchWiz.icns",
        "CFBundleIdentifier": "io.github.linkek.findwiz",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": sys.argv[2],
        "CFBundleVersion": sys.argv[2],
        "LSMinimumSystemVersion": "12.0",
        "NSHighResolutionCapable": True,
    }, file)
PY

plutil -lint "$contents/Info.plist"
codesign --force --sign - --timestamp=none "$contents/MacOS/searchwiz-cli"
codesign --force --sign - --timestamp=none "$contents/MacOS/srw"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict "$app"
tar -czf "$output/searchwiz-macos-$platform.tar.gz" -C "$stage" SearchWiz.app
ln -s /Applications "$stage/Applications"

hdiutil create -ov -volname SearchWiz -srcfolder "$stage" -fs HFS+ -format UDZO \
    "$output/searchwiz-macos-$platform.dmg"
