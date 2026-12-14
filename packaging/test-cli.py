#!/usr/bin/env python3
"""Verify that the packaged CLI can create, reopen, and query a real index."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile


binary = Path(sys.argv[1]).resolve(strict=True)
version = sys.argv[2]
actual_version = subprocess.check_output([binary, "--version"], text=True).strip()
assert actual_version == f"searchwiz-cli {version}", actual_version

with tempfile.TemporaryDirectory(prefix="searchwiz-package-") as directory:
    root = Path(directory)
    fixture = root / "files with spaces"
    fixture.mkdir()
    filename = "searchwiz-package-check.txt"
    sample = fixture / filename
    sample.write_text("SearchWiz", encoding="utf-8")
    matching_file = fixture / "Café.txt"
    matching_file.write_text("file match", encoding="utf-8")
    matching_folder = fixture / "Café folder"
    matching_folder.mkdir()
    cli = [binary, "--state-dir", root / "state", "--json"]

    indexed = json.loads(subprocess.check_output([*cli, "index", fixture]))
    assert indexed["roots"] == 1 and indexed["skipped"] == 0, indexed

    found = json.loads(subprocess.check_output([*cli, "search", filename]))
    files = [Path(hit["path"]).resolve() for hit in found["results"] if hit["kind"] == "file"]
    assert files == [sample.resolve()], found

    unfiltered = json.loads(subprocess.check_output([*cli, "search", "CAFÉ"]))["results"]
    assert {hit["kind"] for hit in unfiltered} == {"file", "directory"}, unfiltered
    for kind, json_kind, expected in (
        ("file", "file", matching_file),
        ("folder", "directory", matching_folder),
    ):
        output = subprocess.check_output([*cli, "search", "CAFÉ", "--kind", kind, "--limit", "1"])
        hits = json.loads(output)["results"]
        assert len(hits) == 1 and hits[0]["kind"] == json_kind, hits
        assert Path(hits[0]["path"]).samefile(expected), hits

    invalid = subprocess.run([*cli, "search", "CAFÉ", "--kind", "symlink"], capture_output=True)
    assert invalid.returncode != 0 and not invalid.stdout, invalid
    assert "--kind requires" in json.loads(invalid.stderr)["error"], invalid.stderr

    other_command = subprocess.run([*cli, "status", "--kind", "file"], capture_output=True)
    assert other_command.returncode != 0 and not other_command.stdout, other_command
    assert "--kind is only for search" in json.loads(other_command.stderr)["error"], other_command.stderr

    help_text = subprocess.check_output([binary, "--state-dir", root / "state", "search", "--help"])
    assert b"--kind file|folder" in help_text, help_text

    rebuilt = subprocess.run([*cli, "rebuild", "--progress"], check=True, capture_output=True)
    assert json.loads(rebuilt.stdout)["roots"] == 1, rebuilt.stdout
    assert b"directories scanned" in rebuilt.stderr, rebuilt.stderr

    absent = subprocess.check_output([binary, "--state-dir", root / "state", "search", "missing-file"])
    assert absent == b"", absent

print(f"{binary.name} {version} indexed and found {filename}.")
