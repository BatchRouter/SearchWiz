#!/usr/bin/env bash
# Check an AppImage's update information, then its commands and window, both mounted and unpacked.
#   bash test-appimage.sh <AppImage> <command> <expected --version output> <window title regex>
set -euo pipefail

image=$(realpath "$1")
command=$2
version=$3
title=$4
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/a folder" "$stage/home"
mkdir -m 700 "$stage/runtime"

file=${image##*/}
(cd "$stage" && "$image" --appimage-extract '*.desktop' >/dev/null)
entry=$(cat "$stage"/squashfs-root/*.desktop)
repository=$(sed -n 's/^X-AppImage-Name=//p' <<< "$entry")
grep -Fxq "Name=$repository" <<< "$entry"
grep -Fxq "X-AppImage-Version=${version##* }" <<< "$entry"
grep -Fxq "X-AppImage-UpdateURL=https://github.com/BatchRouter/$repository" <<< "$entry"
IFS='|' read -r kind owner name tag pattern < <("$image" --appimage-updateinformation)
[[ "$kind|$owner|$name|$tag" == "gh-releases-zsync|BatchRouter|$repository|latest" ]]
# shellcheck disable=SC2053 # The pattern can contain a wildcard, so leave it unquoted.
[[ "$file.zsync" == $pattern ]]
header=$(sed '/^$/q' "$image.zsync" | tr -d '\0')
grep -Fxq "URL: $file" <<< "$header"
grep -Fxq "Length: $(stat -c %s "$image")" <<< "$header"
grep -Fxq "SHA-1: $(sha1sum "$image" | cut -d ' ' -f1)" <<< "$header"
echo 'Update information passed.'

# A path with a space also covers quoting in AppRun.
cp "$image" "$stage/a folder/App.AppImage"
image="$stage/a folder/App.AppImage"
ln -s "$image" "$stage/$command"

for unpack in '' 1; do
    if [[ -z "$unpack" ]] && { [[ ! -w /dev/fuse ]] || ! command -v fusermount3 >/dev/null; }; then
        echo 'Skipped the mounted check: FUSE is not available.'
        continue
    fi
    if [[ -n "$unpack" ]]; then export APPIMAGE_EXTRACT_AND_RUN=1; else unset APPIMAGE_EXTRACT_AND_RUN; fi
    [[ "$("$image" "$command" --version)" == "$version" ]]
    [[ "$("$stage/$command" --version)" == "$version" ]]
    env -u WAYLAND_DISPLAY HOME="$stage/home" XDG_RUNTIME_DIR="$stage/runtime" LIBGL_ALWAYS_SOFTWARE=1 \
        xvfb-run -a bash -se -- "$image" "$title" <<'LAUNCH'
"$1" &
app=$!
trap 'kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true' EXIT
for ((attempt = 0; attempt < 120; attempt++)); do
    kill -0 "$app"
    # The display is private to this check, so any matching window belongs to the AppImage.
    if xdotool search --onlyvisible --name "$2" >/dev/null 2>&1; then exit 0; fi
    sleep 0.25
done
echo 'The AppImage did not display a window.' >&2
exit 1
LAUNCH
    printf 'Commands and window passed (%s).\n' "$([[ -n "$unpack" ]] && echo unpacked || echo mounted)"
done
