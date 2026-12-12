#!/usr/bin/env bash
set -euo pipefail

version=$1
platform=$2
output=$(cd -- "$3" && pwd)
legacy_archive=${4:-}
repo=$(cd -- "$(dirname -- "$0")/../.." && pwd)
stage=$(mktemp -d)
cleanup() {
    if [[ -d "$stage/mount/SearchWiz.app" ]]; then
        hdiutil detach "$stage/mount"
    fi
    rm -rf -- "$stage"
}
trap cleanup EXIT

mkdir "$stage/archive"
tar -xzf "$output/searchwiz-macos-$platform.tar.gz" -C "$stage/archive"
codesign --verify --deep --strict "$stage/archive/SearchWiz.app"
python3 "$repo/packaging/test-cli.py" "$stage/archive/SearchWiz.app/Contents/MacOS/searchwiz-cli" "$version"
python3 "$repo/packaging/test-cli.py" "$stage/archive/SearchWiz.app/Contents/MacOS/srw" "$version"

mkdir "$stage/mount"
hdiutil attach -nobrowse -readonly -mountpoint "$stage/mount" "$output/searchwiz-macos-$platform.dmg"
app="$stage/mount/SearchWiz.app"
[[ "$(readlink "$stage/mount/Applications")" == /Applications ]]
[[ "$(lipo -archs "$app/Contents/MacOS/searchwiz")" == "$(uname -m)" ]]
[[ "$(readlink "$app/Contents/MacOS/findwiz")" == searchwiz ]]
[[ "$(readlink "$app/Contents/MacOS/findwiz-cli")" == searchwiz-cli ]]
[[ "$(readlink "$app/Contents/MacOS/fwz")" == srw ]]
codesign --verify --deep --strict "$app"
python3 "$repo/packaging/test-cli.py" "$app/Contents/MacOS/searchwiz-cli" "$version"
python3 "$repo/packaging/test-cli.py" "$app/Contents/MacOS/srw" "$version"

mkdir "$stage/home"
startup() {
    env -u SEARCHWIZ_STATE_DIR -u FINDWIZ_STATE_DIR HOME="$stage/home" CFFIXED_USER_HOME="$stage/home" \
        "$app/Contents/MacOS/searchwiz-cli" --json startup "$1"
}
agent="$stage/home/Library/LaunchAgents/io.github.linkek.findwiz.plist"
startup status | jq -e '.enabled == false' >/dev/null
startup enable | jq -e '.enabled == true' >/dev/null
startup status | jq -e '.enabled == true' >/dev/null
plutil -lint "$agent"
[[ "$(plutil -extract Label raw -o - "$agent")" == io.github.linkek.findwiz ]]
program=$(plutil -extract ProgramArguments.0 raw -o - "$agent")
[[ "$program" -ef "$app/Contents/MacOS/searchwiz" ]]
[[ "$(plutil -extract ProgramArguments.1 raw -o - "$agent")" == --background ]]
[[ "$(plutil -extract RunAtLoad raw -o - "$agent")" == true ]]
startup disable | jq -e '.enabled == false' >/dev/null
startup status | jq -e '.enabled == false' >/dev/null
[[ ! -e "$agent" ]]
printf 'Verified bundled CLI registration and removal of the disposable SearchWiz launch agent.\n'

if [[ -n "$legacy_archive" ]]; then
    legacy_home="$stage/legacy-home"
    applications="$legacy_home/Applications"
    mkdir -p "$applications" "$legacy_home/fixture"
    tar -xzf "$legacy_archive" -C "$applications"
    legacy_app="$applications/FindWiz.app"
    legacy_cli() {
        env -u SEARCHWIZ_STATE_DIR -u FINDWIZ_STATE_DIR HOME="$legacy_home" CFFIXED_USER_HOME="$legacy_home" \
            "$legacy_app/Contents/MacOS/findwiz-cli" "$@"
    }
    touch "$legacy_home/fixture/previous-index-fixture.txt"
    legacy_cli index "$legacy_home/fixture"
    legacy_cli --json startup enable | jq -e '.enabled == true' >/dev/null
    legacy_agent="$legacy_home/Library/LaunchAgents/io.github.linkek.findwiz.plist"
    legacy_program=$(plutil -extract ProgramArguments.0 raw -o - "$legacy_agent")
    [[ "$legacy_program" -ef "$legacy_app/Contents/MacOS/findwiz" ]]
    mv "$legacy_app" "$stage/previous-findwiz.app"
    ditto "$app" "$legacy_app"
    [[ "$legacy_program" -ef "$legacy_app/Contents/MacOS/searchwiz" ]]
    codesign --verify --deep --strict "$legacy_app"
    legacy_cli --json search previous-index-fixture.txt | jq -e '.results | length == 1' >/dev/null
    legacy_cli --json startup status | jq -e '.enabled == true' >/dev/null
    legacy_cli --json startup disable | jq -e '.enabled == false' >/dev/null
    printf 'Verified manual replacement of FindWiz.app preserves its launch path and index.\n'
fi

SEARCHWIZ_STATE_DIR="$stage/state" swift "$repo/packaging/macos/test-desktop.swift" "$app" "$version"
