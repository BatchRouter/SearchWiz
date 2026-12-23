#!/usr/bin/env bash
set -euo pipefail

version=$1
binaries=$(realpath "$2")
notices=$(realpath "$3")
mkdir -p "$4"
output=$(realpath "$4")
repo=$(cd -- "$(dirname -- "$0")/../.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

portable="$stage/portable"
deb="$stage/deb"
desktop=io.github.linkek.findwiz

mkdir -p "$portable/share/applications" "$portable/share/icons/hicolor/scalable/apps"
install -m 755 "$binaries/searchwiz" "$binaries/searchwiz-cli" "$binaries/srw" "$portable/"
ln -s searchwiz "$portable/findwiz"
ln -s searchwiz-cli "$portable/findwiz-cli"
ln -s srw "$portable/fwz"
install -m 644 "$repo/LICENSE" "$repo/NOTICE" "$notices/THIRD-PARTY-NOTICES.txt" "$notices/COPYRIGHT-library.html" "$portable/"
install -m 644 "$repo/packaging/linux/$desktop.desktop" "$portable/share/applications/"
install -m 644 "$repo/assets/searchwiz.svg" "$portable/share/icons/hicolor/scalable/apps/$desktop.svg"
if [[ -x "$binaries/searchwiz-provider" ]]; then
    install -m 755 "$binaries/searchwiz-provider" "$portable/"
    ln -s searchwiz-provider "$portable/findwiz-provider"
    install -Dm 644 "$repo/integrations/gnome/$desktop.search-provider.ini" \
        "$portable/share/gnome-shell/search-providers/$desktop.search-provider.ini"
    install -Dm 644 "$repo/integrations/gnome/$desktop.SearchProvider.service" \
        "$portable/share/dbus-1/services/$desktop.SearchProvider.service"
fi

desktop-file-validate "$portable/share/applications/$desktop.desktop"
tar -czf "$output/searchwiz-linux-x64.tar.gz" -C "$portable" .
bash "$repo/packaging/linux/appimage.sh" "$portable" "$repo/packaging/linux/$desktop.desktop" \
    "$repo/assets/searchwiz.svg" searchwiz x64 "$version" SearchWiz "$output/searchwiz-linux-x64.AppImage"

mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/share/doc/searchwiz" "$stage/debian"
install -m 755 "$portable"/searchwiz* "$portable/srw" "$deb/usr/bin/"
cp -P "$portable"/findwiz* "$portable/fwz" "$deb/usr/bin/"
cp -a "$portable/share/." "$deb/usr/share/"
install -m 644 "$portable/LICENSE" "$deb/usr/share/doc/searchwiz/copyright"
install -m 644 "$portable/NOTICE" "$portable/THIRD-PARTY-NOTICES.txt" "$portable/COPYRIGHT-library.html" "$deb/usr/share/doc/searchwiz/"

cat > "$stage/debian/control" <<'CONTROL'
Source: searchwiz
Maintainer: SearchWiz contributors <Linkek@users.noreply.github.com>

Package: searchwiz
Architecture: amd64
Description: Fast local search for files and folders by name
CONTROL
dependencies=$(cd -- "$stage" && dpkg-shlibdeps -O "$deb"/usr/bin/searchwiz* "$deb/usr/bin/srw")
dependencies=${dependencies#shlibs:Depends=}

cat > "$deb/DEBIAN/control" <<CONTROL
Package: searchwiz
Version: $version
Architecture: amd64
Section: utils
Priority: optional
Maintainer: SearchWiz contributors <Linkek@users.noreply.github.com>
Homepage: https://batchrouter.github.io/SearchWiz/
Conflicts: findwiz
Replaces: findwiz
Provides: findwiz
Depends: $dependencies, libegl1, libgl1, libwayland-client0, libwayland-cursor0, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2, xdg-utils
Recommends: libgl1-mesa-dri
Description: Fast local search for files and folders by name
 SearchWiz provides a graphical search window and a command-line interface
 (searchwiz-cli, also available as srw) for searching a local index of
 selected folders.
CONTROL

chmod 755 "$deb"
dpkg-deb --root-owner-group --build "$deb" "$output/searchwiz-linux-x64.deb"
