#!/bin/sh
# Installs SearchWiz for this account on Linux or macOS.
#   curl -fsSL https://batchrouter.github.io/SearchWiz/install.sh | sh
#   sh install.sh [--version vX.Y.Z]
set -eu

# The shell reads all of this before it runs a line, so half a download does nothing.
main() {
    fail() {
        printf 'SearchWiz install: %s\n' "$*" >&2
        exit 1
    }

    base=https://github.com/BatchRouter/SearchWiz/releases
    source=$base/latest/download
    case "$#" in
        0) ;;
        2)
            [ "$1" = --version ] || fail 'Usage: sh install.sh [--version v0.3.0]'
            printf '%s\n' "$2" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' ||
                fail 'Use a release tag such as v0.3.0.'
            source=$base/download/$2
            ;;
        *) fail 'Usage: sh install.sh [--version v0.3.0]' ;;
    esac

    case "$(uname -s):$(uname -m)" in
        Linux:x86_64) asset=searchwiz-linux-x64.tar.gz ;;
        Linux:aarch64 | Linux:arm64) asset=searchwiz-linux-arm64.tar.gz ;;
        Darwin:arm64) asset=searchwiz-macos-apple-silicon.dmg ;;
        Darwin:x86_64)
            if [ "$(sysctl -in sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
                asset=searchwiz-macos-apple-silicon.dmg
            else
                asset=searchwiz-macos-intel.dmg
            fi
            ;;
        *) fail 'SearchWiz runs on 64-bit Linux and macOS computers with an Intel, AMD or ARM processor.' ;;
    esac

    scratch=$(mktemp -d)
    install_work=
    install_lock=
    app=
    legacy_app=
    mounted=
    cleanup() {
        if [ -n "$mounted" ]; then hdiutil detach "$mounted" -quiet || true; fi
        if [ -n "$install_work" ]; then
            if [ -e "$install_work/previous.app" ] && [ ! -e "$app" ]; then
                mv -- "$install_work/previous.app" "$app" ||
                    printf 'Previous SearchWiz app retained at %s/previous.app.\n' "$install_work" >&2
            fi
            if [ -e "$install_work/previous-findwiz.app" ] && [ ! -e "$legacy_app" ]; then
                mv -- "$install_work/previous-findwiz.app" "$legacy_app" ||
                    printf 'Previous FindWiz app retained at %s/previous-findwiz.app.\n' "$install_work" >&2
            fi
            if { [ ! -e "$install_work/previous.app" ] || [ -e "$app" ]; } &&
               { [ ! -e "$install_work/previous-findwiz.app" ] || [ -e "$legacy_app" ]; }; then
                rm -rf -- "$install_work"
            fi
        fi
        if [ -n "$install_lock" ]; then rmdir "$install_lock" || true; fi
        rm -rf -- "$scratch"
    }
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM

    download() {
        curl --proto '=https' --proto-redir '=https' --retry 3 -fLsS "$source/$1" -o "$scratch/$1"
    }
    download SHA256SUMS
    download "$asset"
    expected=$(awk -v asset="$asset" '$2 == asset || $2 == "*" asset { print tolower($1) }' "$scratch/SHA256SUMS")
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$scratch/$asset")
    else
        actual=$(shasum -a 256 "$scratch/$asset")
    fi
    [ "$expected" = "${actual%% *}" ] || fail 'The downloaded package failed SHA-256 verification.'

    bin=$HOME/.local/bin
    install -d "$bin"
    case "$asset" in
        *.tar.gz)
            data=${XDG_DATA_HOME:-"$HOME/.local/share"}
            case "$data" in /*) ;; *) data="$HOME/.local/share" ;; esac
            desktop=io.github.linkek.findwiz
            tar -xzf "$scratch/$asset" -C "$scratch"
            install -m 755 "$scratch/searchwiz" "$scratch/searchwiz-cli" "$scratch/srw" "$scratch/searchwiz-provider" "$bin/"
            old_install=no
            if [ -f "$data/applications/$desktop.desktop" ] &&
               grep -Fxq 'Name=FindWiz' "$data/applications/$desktop.desktop"; then
                old_install=yes
            fi
            for alias in findwiz findwiz-cli fwz findwiz-provider; do
                target=$(readlink "$scratch/$alias")
                if [ ! -e "$bin/$alias" ] && [ ! -L "$bin/$alias" ]; then
                    ln -s "$target" "$bin/$alias"
                elif [ "$old_install" = yes ] && [ "$alias" != findwiz-provider ] &&
                     [ -f "$bin/$alias" ] && [ ! -L "$bin/$alias" ]; then
                    # Older FindWiz releases did not install fwz. Keep a different tool at that name.
                    if [ "$alias" = fwz ] && ! LC_ALL=C grep -aFq 'FindWiz searches a local filename index.' "$bin/$alias"; then
                        continue
                    fi
                    ln -sf "$target" "$bin/$alias"
                fi
            done
            install -d "$data/applications" "$data/icons/hicolor/scalable/apps" "$data/doc/searchwiz"
            install -m 644 "$scratch/share/icons/hicolor/scalable/apps/$desktop.svg" "$data/icons/hicolor/scalable/apps/"
            # The last one is from before 0.4.8.
            for document in LICENSE NOTICE THIRD-PARTY-NOTICES.txt RUST-COPYRIGHT.html COPYRIGHT-library.html; do
                if [ -f "$scratch/$document" ]; then install -m 644 "$scratch/$document" "$data/doc/searchwiz/"; fi
            done
            executable=$(printf '%s\n' "$bin/searchwiz" |
                sed 's/\\/\\\\/g; s/["$`]/\\&/g; s/\\/\\\\/g; s/%/%%/g')
            while IFS= read -r line; do
                case "$line" in
                    Exec=*) printf 'Exec="%s"\n' "$executable" ;;
                    *) printf '%s\n' "$line" ;;
                esac
            done < "$scratch/share/applications/$desktop.desktop" > "$scratch/launcher.desktop"
            install -m 644 "$scratch/launcher.desktop" "$data/applications/$desktop.desktop"
            printf 'SearchWiz is available from the application menu or at %s/searchwiz.\n' "$bin"
            ;;
        *.dmg)
            applications=$HOME/Applications
            app=$applications/SearchWiz.app
            legacy_app=$applications/FindWiz.app
            install -d "$applications"
            # Older scripts used two different lock paths. Leave both alone.
            candidate_lock=$applications/.searchwiz-installing
            mkdir "$candidate_lock" || fail "An installation is active in $applications."
            install_lock=$candidate_lock
            mkdir "$scratch/mount"
            hdiutil attach -nobrowse -readonly -mountpoint "$scratch/mount" "$scratch/$asset" >/dev/null
            mounted=$scratch/mount
            is_wiz_bundle() {
                [ -d "$1" ] && [ ! -L "$1" ] &&
                    [ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$1/Contents/Info.plist" 2>/dev/null)" = io.github.linkek.findwiz ]
            }
            if { [ -e "$app" ] || [ -L "$app" ]; } && ! is_wiz_bundle "$app"; then
                fail "An unrelated application already exists at $app."
            fi
            for command in searchwiz-cli srw; do
                target=$app/Contents/MacOS/$command
                if [ -e "$bin/$command" ] || [ -L "$bin/$command" ]; then
                    [ "$(readlink "$bin/$command" || true)" = "$target" ] ||
                        fail "An unrelated command already exists at $bin/$command."
                fi
            done
            install_work=$(mktemp -d "$applications/.searchwiz.XXXXXXXX")
            ditto "$mounted/SearchWiz.app" "$install_work/SearchWiz.app"
            codesign --verify --deep --strict "$install_work/SearchWiz.app"
            if [ -e "$app" ]; then mv -- "$app" "$install_work/previous.app"; fi
            mv -- "$install_work/SearchWiz.app" "$app" || fail "Could not move SearchWiz into $applications."
            if is_wiz_bundle "$legacy_app"; then
                mv -- "$legacy_app" "$install_work/previous-findwiz.app"
                ln -s "$app" "$legacy_app"
            fi
            for command in searchwiz-cli srw findwiz-cli fwz; do
                if [ ! -e "$bin/$command" ] && [ ! -L "$bin/$command" ]; then
                    ln -s "$app/Contents/MacOS/$command" "$bin/$command"
                fi
            done
            printf 'SearchWiz is available at %s.\n' "$app"
            ;;
    esac
    printf '%s\n' 'Run "$HOME/.local/bin/srw" --help (or searchwiz-cli), or add "$HOME/.local/bin" to PATH.'
}
# In braces, so that a cut in this line runs nothing either.
{ main "$@"; }
