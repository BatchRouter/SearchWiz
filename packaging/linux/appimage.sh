#!/usr/bin/env bash
# Build an AppImage from an app's portable Linux files.
#   bash appimage.sh <payload> <desktop entry> <icon> <default command> <x64|arm64> <version> <repository> <output>
# The payload is copied to usr/bin with its layout intact, so commands still find files beside them.
# Update tools read the embedded release address and <output>.zsync. The app itself never checks for updates.
set -euo pipefail

payload=$(realpath "$1")
desktop=$(realpath "$2")
icon=$(realpath "$3")
command=$4
arch=$5
version=$6
repository=$7
output=$(realpath -m "$8")
file=${output##*/}
here=$(cd -- "$(dirname -- "$0")" && pwd)

# https://github.com/AppImage/type2-runtime/releases/tag/20251108
case "$arch" in
    x64) machine=x86_64 digest=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    arm64) machine=aarch64 digest=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) echo "Unknown architecture: $arch" >&2; exit 2 ;;
esac
[[ -f "$payload/$command" && -x "$payload/$command" ]]
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$repository" =~ ^[A-Za-z0-9-]+$ ]]
desktop-file-validate "$desktop"

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
curl --proto '=https' --proto-redir '=https' --retry 3 -fLsS -o "$stage/runtime" \
    "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$machine"
printf '%s  %s\n' "$digest" "$stage/runtime" | sha256sum --check --quiet --strict

# The runtime reserves a section for the update address. A version in the filename becomes a wildcard.
update="gh-releases-zsync|BatchRouter|$repository|latest|${file//"$version"/*}.zsync"
read -r offset size < <(readelf -SW "$stage/runtime" |
    sed -nE 's/.* \.upd_info +PROGBITS +[0-9a-f]+ +([0-9a-f]+) +([0-9a-f]+) .*/\1 \2/p')
((${#update} < 16#$size))
printf '%s' "$update" | dd of="$stage/runtime" bs=1 seek=$((16#$offset)) conv=notrunc status=none

app="$stage/app"
name=$(sed -n 's/^Icon=//p' "$desktop")
mkdir -p "$app/usr/bin"
cp -a "$payload"/. "$app/usr/bin/"
entry="$app/${desktop##*/}"
homepage="https://github.com/BatchRouter/$repository"
awk -v fields="X-AppImage-Name=$repository\nX-AppImage-Version=$version\nX-AppImage-Arch=$machine\nX-AppImage-Homepage=$homepage\nX-AppImage-UpdateURL=$homepage" \
    '{ print } $0 == "[Desktop Entry]" { print fields }' "$desktop" > "$entry"
chmod 644 "$entry"
desktop-file-validate "$entry"
install -m 644 "$icon" "$app/$name.${icon##*.}"
ln -s "$name.${icon##*.}" "$app/.DirIcon"
install -Dm 644 "$here/appimage-runtime-LICENSE.txt" "$app/usr/share/doc/appimage-runtime/LICENSE"
# Some desktops lack the X11 keyboard library. Its two halves share private structures, so ship them together.
mkdir -p "$app/usr/lib/fallback"
for library in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
    path=$(ldconfig -p | awk -v name="$library" '$1 == name && !path { path = $NF } END { print path }')
    [[ -n "$path" ]] || { echo "Install $library to build the AppImage." >&2; exit 1; }
    install -m 644 "$path" "$app/usr/lib/fallback/$library"
done
for package in libxkbcommon0 libxkbcommon-x11-0 libxcb-xkb1; do
    install -Dm 644 "/usr/share/doc/$package/copyright" "$app/usr/share/doc/$package/copyright"
done
cat > "$app/AppRun" <<APPRUN
#!/bin/sh
# Run the command named by a symlink or the first argument; otherwise open $command.
root=\$(dirname "\$(readlink -f "\$0")")
bin="\$root/usr/bin"
if ! PATH="\$PATH:/sbin:/usr/sbin" ldconfig -p 2>/dev/null | grep -q 'libxkbcommon-x11\.so\.0'; then
    export LD_LIBRARY_PATH="\$root/usr/lib/fallback\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}"
fi
called=\${ARGV0##*/}
if [ -n "\$called" ] && [ -f "\$bin/\$called" ] && [ -x "\$bin/\$called" ]; then
    exec "\$bin/\$called" "\$@"
fi
case "\${1-}" in
    '' | */*) ;;
    *) if [ -f "\$bin/\$1" ] && [ -x "\$bin/\$1" ]; then
        called=\$1
        shift
        exec "\$bin/\$called" "\$@"
    fi ;;
esac
exec "\$bin/$command" "\$@"
APPRUN
chmod 755 "$app" "$app/AppRun"

mksquashfs "$app" "$stage/image" -noappend -all-root -no-xattrs -comp zstd -quiet -no-progress
mkdir -p "$(dirname -- "$output")"
cat "$stage/runtime" "$stage/image" > "$output"
chmod 755 "$output"
# A relative URL makes update tools fetch the AppImage from the same release as its .zsync file.
zsyncmake -u "$file" -o "$output.zsync" "$output"
