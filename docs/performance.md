# SearchWiz index performance

SearchWiz stores each parent path once per index and keeps the original native basename bytes on each entry. Its trigram index stores document IDs without character offsets. Searches use those IDs to narrow candidates, then check the full case-folded basename before returning a hit. SQLite still provides live commits, snapshot reads and atomic filesystem updates.

## Release benchmarks

On Windows 11 with a Ryzen 5 3600, an NVMe NTFS volume and 500,001 synthetic entries, the SearchWiz database used **131.0 MiB**, down from **248.6 MiB** in FindWiz 0.2.2, a 47.3% reduction. Building and checkpointing took **12.53 seconds**, down from **118.67 seconds** in that paired run. Build time is sensitive to caches, concurrent workloads and path layout.

A second run with 150,001 entries and reversed build order reduced database size from 74.6 to 39.5 MiB and build time from 24.30 to 3.08 seconds. Short-query and live-rename timings varied across runs.

A separate end-to-end CLI check crawled 12,000 empty files in 120 nested folders with Unicode names. Across three builds per version, FindWiz took a median of 1.317 seconds and wrote a 5,619,712-byte index. SearchWiz took a median of 0.333 seconds and wrote a 2,277,376-byte index. Both returned the same ordered search results and reported 12,254 indexed entries including directories.

| Workload | FindWiz 0.2.2 | SearchWiz 0.3.0 | Static packed file |
| --- | ---: | ---: | ---: |
| Size (MiB) | 248.6 | 131.0 | 45.9 |
| Build and persist (s) | 118.670 | 12.527 | 0.775 |
| Warm reopen (ms) | 2.015 | 1.898 | 1,071.857 |
| One Unicode substring hit (ms) | 0.972 | 0.471 | 63.157 |
| Sparse substring, 80 results (ms) | 1.381 | 1.013 | 1.804 |
| Broad prefix, 80 results (ms) | 0.162 | 0.206 | 0.104 |
| Broad substring, 80 results (ms) | 0.627 | 0.436 | 0.179 |
| Absent substring, 3+ characters (ms) | 0.329 | 0.415 | 65.151 |
| Absent one-character query (ms) | 165.441 | 249.100 | 99.784 |
| Common one-character query, 80 results (ms) | 3.754 | 6.058 | 2.329 |
| Atomic two-path rename (ms) | 3.272 | 7.263 | — |

The fixture uses three roots, shallow and deep paths, Unicode names and a synthetic Windows UNC prefix. It creates rows through each release's normal entry writer. The build includes writes and checkpointing. It excludes path generation and filesystem enumeration. Search measurements are medians of 15 warm trials on open connections, with ordered results checked against the generated filenames. SQLite reopen is the median of 15 openings. The packed file was reopened once per run and parsed into memory. Neither run flushed the operating system cache or controlled other host load. The UNC fixture tests stored path representation. It makes no network requests.

The packed-file prototype uses a parent dictionary, variable-length integers and a contiguous table of names. It is smaller and quicker to write. Selective and missing substrings require scanning names, and reopening rebuilds the in-memory lookup order. The prototype covers immutable snapshots. Crash recovery, concurrent snapshots and live writes would require additional design. SQLite answered selective queries much faster and provides those production behaviors. One- and two-character substring searches can still scan the name index.

## Existing index folders

Search and status can still read database versions 1 and 2. The first writable open upgrades the existing index in one SQLite transaction, at its configured path. An interrupted or failed transaction leaves the previous snapshot available. The first writable open can take longer and may need temporary free space.

SearchWiz attempts to reclaim unused pages after upgrading when SQLite can checkpoint the journal and the index and temporary volumes have enough free space. If reclamation was deferred, `srw storage compact` can reclaim pages at the same location. Compaction itself also needs temporary free space. If a reader holds a snapshot after compaction, SQLite may defer reclaiming the journal until the reader closes. Storage relocation writes a compact copy before switching the profile to the new location.

A Windows migration test measured a 638,976-byte v2 index at 724,992 bytes immediately after upgrading and checkpointing without reclamation. Automatic reclamation and explicit compaction both reduced it to 368,640 bytes at its original path and preserved the search results.

## Reproduce the comparison

Run the release benchmark from the SearchWiz repository. It creates and removes its own temporary directory. Set `SEARCHWIZ_BENCH_DIR` to use an existing scratch directory on a specific volume. Keep the same scratch volume and entry count for both builds.

```powershell
$env:SEARCHWIZ_BENCH_ENTRIES = '500000'
cargo test --locked --release --no-default-features --lib benchmark_index_layouts -- --ignored --nocapture

$baseline = Join-Path ([System.IO.Path]::GetTempPath()) "findwiz-baseline-$([guid]::NewGuid())"
git worktree add --detach $baseline e0a7e1a
Copy-Item src/index/benchmark.rs "$baseline/src/index/benchmark.rs"
Copy-Item src/index/benchmark "$baseline/src/index/benchmark" -Recurse
Add-Content "$baseline/src/index.rs" "`n#[cfg(test)]`nmod benchmark;"
cargo test --manifest-path "$baseline/Cargo.toml" --locked --release --no-default-features --lib benchmark_index_layouts -- --ignored --nocapture
```

The current CLI can also be compared with ripgrep on generated files. Use `--check-only --check-background` to check correctness and live notifications without ripgrep. On Windows, pass the `.exe` path.

```sh
cargo build --locked --release --no-default-features --bin searchwiz-cli
python3 scripts/search-acceptance.py --cli target/release/searchwiz-cli --files 100000 --repeats 7
```
