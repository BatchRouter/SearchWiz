"""Checks what only SearchWiz has, after BuildWiz has checked its files: a real index, results in GNOME,
starting at sign-in, and updates from FindWiz 0.2.2. It installs the app, so run it on a computer for tests.

    python3 packaging/test_files.py <system>
"""

import hashlib
import json
import os
import plistlib
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.request
import zipfile
from pathlib import Path

VERSION = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
DIST = Path("dist").resolve()
ID = "io.github.linkek.findwiz"
# The last files with the name FindWiz.
FINDWIZ = {
    "windows-x64": ("findwiz-windows-x64-setup.exe", "85bd30725fa3f306243154a4db6b6c716bc123d0af77cb77b6a8cc4a3bb5c018"),
    "linux-x64": ("findwiz-linux-x64.deb", "2107cd4ffc2c48af6659ed742661dc47a284ae9af6214df4bd66af48ba18a2ae"),
    "macos-intel": ("findwiz-macos-intel.tar.gz", "a98dca9daa4a0fe7de2761f4ff8ce31c9ae04f129088bba6016c0bf7fcf141eb"),
    "macos-apple-silicon": ("findwiz-macos-apple-silicon.tar.gz", "7872a6d0fbc3af6cd3070c7ee6ea9ad906dbd7a56adda7eb907cd1886dc78b54"),
}


def run(*words, **more):
    print("+", *words, flush=True)
    return subprocess.run([str(word) for word in words], check=True, **more)


def says(*words, **more):
    return run(*words, stdout=subprocess.PIPE, text=True, encoding="utf-8", **more).stdout.strip()


def findwiz(system, work):
    name, digest = FINDWIZ[system]
    with urllib.request.urlopen(f"https://github.com/BatchRouter/SearchWiz/releases/download/v0.2.2/{name}", timeout=120) as answer:
        body = answer.read()
    assert hashlib.sha256(body).hexdigest() == digest, f"{name} is not the published file"
    (work / name).write_bytes(body)
    return work / name


def found(cli, name, *more, **options):
    """The files with that name in the index."""
    hits = json.loads(says(cli, *more, "--json", "search", name, **options))["results"]
    return [Path(hit["path"]).resolve() for hit in hits if hit["kind"] == "file"]


def check_index(*programs):
    """Each command makes an index, opens it again and finds a file."""
    for program in programs:
        assert says(program, "--version") == f"searchwiz-cli {VERSION}"
        with tempfile.TemporaryDirectory(prefix="searchwiz-") as place:
            folder, state = Path(place, "files with spaces"), ["--state-dir", Path(place, "state")]
            folder.mkdir()
            sample = folder / "searchwiz-package-check.txt"
            sample.write_text("SearchWiz", encoding="utf-8")
            counts = json.loads(says(program, *state, "--json", "index", folder))
            assert counts["roots"] == 1 and counts["skipped"] == 0, counts
            assert found(program, sample.name, *state) == [sample.resolve()]
            check_kinds(program, folder, state)


def check_kinds(program, folder, state):
    """--kind narrows a search before --limit counts, and --progress leaves the result alone."""
    (folder / "Café.txt").write_text("a file", encoding="utf-8")
    (folder / "Café folder").mkdir()
    rebuilt = subprocess.run([str(word) for word in (program, *state, "--json", "rebuild", "--progress")], check=True, capture_output=True)
    assert json.loads(rebuilt.stdout)["roots"] == 1 and b"folders scanned" in rebuilt.stderr, rebuilt
    for kind, shown, expected in ("file", "file", folder / "Café.txt"), ("folder", "directory", folder / "Café folder"):
        hits = json.loads(says(program, *state, "--json", "search", "CAFÉ", "--kind", kind, "--limit", "1"))["results"]
        assert len(hits) == 1 and hits[0]["kind"] == shown and Path(hits[0]["path"]).samefile(expected), hits
    assert says(program, *state, "search", "no-such-name") == ""


def older_index(program, work, **more):
    """An index from FindWiz, that SearchWiz must be able to read."""
    folder = work / "older files"
    folder.mkdir()
    (folder / "previous-index-fixture.txt").write_text("FindWiz", encoding="utf-8")
    run(program, "index", folder, **more)


def check_older_index(program, **more):
    assert len(found(program, "previous-index-fixture.txt", **more)) == 1


def startup(program, action, **more):
    return json.loads(says(program, "--json", "startup", action, **more))["enabled"]


GNOME = f"gdbus call --session --dest {ID}.SearchProvider --object-path /io/github/linkek/findwiz/SearchProvider --method org.gnome.Shell.SearchProvider2."


def check_gnome(work):
    """Runs in a D-Bus session of its own."""
    folder = work / "gnome"
    folder.mkdir()
    (folder / "searchwiz-gnome-packaged.txt").touch()
    os.environ["SEARCHWIZ_STATE_DIR"] = str(work / "gnome state")
    run("/usr/bin/searchwiz-cli", "index", folder)
    script = f"""for try in 1 2 3 4 5; do
        id=$({GNOME}GetInitialResultSet "['searchwiz-gnome-packaged.txt']" | sed -nE "s/.*'([0-9a-f]+:[0-9a-f]+:[0-9a-f]+)'.*/\\1/p")
        if [ -n "$id" ]; then {GNOME}GetResultMetas "['$id']"; exit; fi
        sleep 0.25
    done"""
    assert "searchwiz-gnome-packaged.txt" in says("dbus-run-session", "--", "bash", "-euc", script), "GNOME got no result"
    del os.environ["SEARCHWIZ_STATE_DIR"]


def linux(system, work):
    with tarfile.open(DIST / f"searchwiz-{system}.tar.gz") as archive:
        archive.extractall(work / "archive", filter="data")
    check_index(work / "archive/searchwiz-cli", work / "archive/srw")
    older = os.environ | {"FINDWIZ_STATE_DIR": str(work / "older state")}
    installed = [f"/usr/bin/{name}" for name in ("searchwiz-cli", "srw", "findwiz-cli", "fwz")]
    if system in FINDWIZ:
        run("sudo", "apt-get", "install", "-y", findwiz(system, work))
        older_index("/usr/bin/findwiz-cli", work, env=older)
    run("sudo", "apt-get", "install", "-y", DIST / f"searchwiz-{system}.deb")
    if system in FINDWIZ:
        check_older_index("/usr/bin/searchwiz-cli", env=older)
        state = subprocess.run(["dpkg-query", "-W", "-f", "${db:Status-Status}", "findwiz"], capture_output=True, text=True).stdout
        assert state != "installed", "The package did not replace FindWiz"
    check_index(*installed)
    check_gnome(work)
    run("sudo", "dpkg", "-r", "searchwiz")
    package = DIST / f"searchwiz-{system}.rpm"
    assert "libc.so.6(GLIBC_" in says("rpm", "-qp", "--requires", package)
    run("sudo", "rpm", "-i", "--nodeps", package)
    check_index(*installed)
    run("sudo", "rpm", "-e", "searchwiz")


CURL = """#!/bin/sh
while [ "$1" != -o ]; do case "$1" in https:*) name=${1##*/} ;; esac; shift; done
exec cp "$TEST_FILES/$name" "$2"
"""


def check_installer(work):
    """install.sh leaves the lock of an old script alone, and stops for another one that is busy."""
    home, tools, files = work / "installer home", work / "tools", work / "files"
    for folder in home / "Applications/.findwiz-install.lock", tools, files:
        folder.mkdir(parents=True)
    images = [shutil.copy(image, files) for image in DIST.glob("*.dmg")]
    (files / "SHA256SUMS").write_text("".join(f"{hashlib.sha256(Path(image).read_bytes()).hexdigest()}  {Path(image).name}\n" for image in images))
    (tools / "curl").write_text(CURL)
    (tools / "curl").chmod(0o755)
    env = os.environ | {"HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}", "TEST_FILES": str(files)}
    lock = home / "Applications/.searchwiz-installing"
    for _ in range(2):
        run("sh", "install.sh", "--version", f"v{VERSION}", env=env)
        assert not lock.exists() and (home / "Applications/.findwiz-install.lock").is_dir()
        assert says(home / ".local/bin/srw", "--version").endswith(VERSION)
    lock.mkdir()
    second = subprocess.run(["sh", "install.sh", "--version", f"v{VERSION}"], env=env, capture_output=True, text=True)
    assert second.returncode and "An installation is active" in second.stderr and lock.is_dir(), second


def macos(system, work):
    if system == "macos-universal":
        image = work / "image"
        run("hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", image, DIST / f"searchwiz-{system}.dmg")
        try:
            run("ditto", image / "SearchWiz.app", work / "SearchWiz.app")
        finally:
            run("hdiutil", "detach", "-force", image)
    else:
        run("tar", "-xzf", DIST / f"searchwiz-{system}.tar.gz", "-C", work)
    app = work / "SearchWiz.app"
    programs = app / "Contents/MacOS"
    check_index(programs / "searchwiz-cli", programs / "srw")
    if system == "macos-universal":
        if subprocess.run(["arch", "-x86_64", "/usr/bin/true"]).returncode == 0:
            assert says("arch", "-x86_64", programs / "searchwiz-cli", "--version") == f"searchwiz-cli {VERSION}"
        return

    def home(name):
        folder = work / name
        folder.mkdir()
        # A state folder of its own turns sign-in off.
        env = {key: value for key, value in os.environ.items() if not key.endswith("WIZ_STATE_DIR")}
        return {"env": env | {"HOME": str(folder), "CFFIXED_USER_HOME": str(folder)}}, folder / f"Library/LaunchAgents/{ID}.plist"

    own, agent = home("home")
    cli = programs / "searchwiz-cli"
    assert not startup(cli, "status", **own)
    assert startup(cli, "enable", **own) and startup(cli, "status", **own)
    entry = plistlib.loads(agent.read_bytes())
    assert entry["Label"] == ID and entry["RunAtLoad"] is True and entry["ProgramArguments"][1:] == ["--background"], entry
    assert Path(entry["ProgramArguments"][0]).samefile(programs / "searchwiz")
    assert not startup(cli, "disable", **own) and not startup(cli, "status", **own) and not agent.exists()

    check_installer(work)

    # Someone put the new app where FindWiz.app was. Its paths and its index still work.
    own, agent = home("older home")
    place = Path(own["env"]["HOME"], "Applications")
    place.mkdir()
    run("tar", "-xzf", findwiz(system, work), "-C", place)
    older = place / "FindWiz.app/Contents/MacOS/findwiz-cli"
    older_index(older, work, **own)
    assert startup(older, "enable", **own)
    start = Path(plistlib.loads(agent.read_bytes())["ProgramArguments"][0])
    assert start.samefile(place / "FindWiz.app/Contents/MacOS/findwiz")
    (place / "FindWiz.app").rename(work / "previous.app")
    run("ditto", app, place / "FindWiz.app")
    run("codesign", "--verify", "--deep", "--strict", place / "FindWiz.app")
    assert start.samefile(place / "FindWiz.app/Contents/MacOS/searchwiz")
    check_older_index(older, **own)
    assert startup(older, "status", **own) and not startup(older, "disable", **own)


def windows(system, work):
    import winreg

    def value(key, name):
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as opened:
                return winreg.QueryValueEx(opened, name)[0]
        except FileNotFoundError:
            return None

    def entry():
        return (value(r"Software\Microsoft\Windows\CurrentVersion\Run", ID) or "").lower()

    def start(program):
        return f'"{program}" --background'.lower()

    def path():
        return value("Environment", "Path")

    def shortcut(name):
        file = Path(os.environ["APPDATA"], rf"Microsoft\Windows\Start Menu\Programs\{name}.lnk")
        command = "(New-Object -ComObject WScript.Shell).CreateShortcut($env:TEST_LINK).TargetPath"
        return Path(says("powershell", "-NoProfile", "-Command", command, env=os.environ | {"TEST_LINK": str(file)})) if file.exists() else None

    def quietly(program):
        run(program, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", timeout=300)

    def left(place):
        """What the uninstaller did not remove."""
        files = [place / name for name in ("searchwiz.exe", "findwiz.exe", "unins000.exe") if (place / name).exists()]
        links = [name for name in ("SearchWiz", "FindWiz") if shortcut(name)]
        return files + links + ([entry()] if entry() else []) + ([path()] if path() != before else [])

    commands = [f"{name}.exe" for name in ("searchwiz-cli", "srw", "findwiz-cli", "fwz")]
    with zipfile.ZipFile(DIST / f"searchwiz-{system}-portable.zip") as archive:
        archive.extractall(work / "archive")
    check_index(*(work / "archive" / name for name in commands))
    program = (work / "archive/searchwiz.exe").read_bytes()
    header = struct.unpack_from("<I", program, 60)[0]
    assert struct.unpack_from("<H", program, header + 92)[0] == 2, "searchwiz.exe opens a terminal"

    before = path()
    state = os.environ | {"FINDWIZ_STATE_DIR": str(work / "older state")}
    setup = DIST / f"searchwiz-{system}-setup.exe"
    programs = Path(os.environ["LOCALAPPDATA"], "Programs")
    for older in [False, True] if system in FINDWIZ else [False]:
        place = programs / ("FindWiz" if older else "SearchWiz")
        cli = place / "searchwiz-cli.exe"
        assert not left(place)
        if older:
            quietly(findwiz(system, work))
            assert startup(place / "findwiz-cli.exe", "enable")
            assert entry() == start(place / "findwiz.exe")
            older_index(place / "findwiz-cli.exe", work, env=state)
        for _ in range(2):
            quietly(setup)
            check_index(*(place / name for name in commands))
            assert shortcut("SearchWiz") == place / "searchwiz.exe"
            assert (path() or "").split(";").count(str(place)) == 1
        if older:
            assert startup(cli, "status") and entry() == start(place / "searchwiz.exe")
            assert shortcut("FindWiz") == place / "findwiz.exe"
            check_older_index(cli, env=state)
            assert not startup(cli, "disable")
        assert not startup(cli, "status") and startup(cli, "enable") and startup(cli, "status")
        assert entry() == start(place / "searchwiz.exe")
        assert not startup(cli, "disable") and not startup(cli, "status") and not entry()
        # The uninstaller has to remove this one. It ends its work in a second process.
        assert startup(cli, "enable")
        quietly(place / "unins000.exe")
        for _ in range(40):
            if not left(place):
                break
            time.sleep(0.5)
        assert not left(place), left(place)


if __name__ == "__main__":
    chosen = sys.argv[1]
    if not re.fullmatch(r"(linux|macos|windows)-[a-z0-9-]+", chosen):
        sys.exit(__doc__)
    with tempfile.TemporaryDirectory(prefix="searchwiz-files-", ignore_cleanup_errors=True) as place:
        {"linux": linux, "macos": macos, "windows": windows}[chosen.split("-")[0]](chosen, Path(place).resolve())
    print(f"SearchWiz's own checks passed on {chosen}.")
