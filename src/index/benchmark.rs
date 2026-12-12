//! Reusable benchmark of the production index and a static packed-file design.
//! This module also works unchanged when placed in the v2 source tree.

mod packed;

use super::{EntryKind, EntryWriter, FileChanges, Index, SearchHit, path_bytes, search_key};
use rusqlite::params;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

struct Item {
    root: usize,
    parent: PathBuf,
    name: String,
    key: String,
    kind: EntryKind,
}

impl Item {
    fn new(root: usize, parent: PathBuf, name: String, kind: EntryKind) -> Self {
        Self {
            root,
            parent,
            key: search_key(&name),
            name,
            kind,
        }
    }

    fn hit(&self) -> SearchHit {
        SearchHit {
            path: self.parent.join(&self.name),
            kind: self.kind,
        }
    }
}

fn fixture(roots: &[PathBuf], count: usize) -> Vec<Item> {
    let teams = [
        "Operations",
        "Service Desk",
        "Flight Systems",
        "Trésorerie",
        "開発",
        "Архив",
    ];
    let kinds = [
        "Ledger",
        "Photo",
        "Scene",
        "Build",
        "Invoice",
        "Karte",
        "Straße",
        "Café",
        "データ",
    ];
    let extensions = ["pdf", "toml", "txt", "JPG", "gz", "csv", "json", "webp"];
    let mut items = Vec::with_capacity(count + 1);
    for i in 0..count {
        let group = i / 96;
        let root = group % roots.len();
        let base = &roots[root];
        let parent = if i.is_multiple_of(29) {
            base.clone()
        } else if i.is_multiple_of(37) {
            base.join(format!(
                "Isolated project {i:07}/very long project name and customer delivery/2024"
            ))
        } else if group % 4 == 0 {
            base.join(format!("batch-{group:05}"))
        } else {
            base.join(format!("{}/2026/{:02}/United rollout deliverables - département {group:05}/project assets/backup",
                teams[group % teams.len()], group % 12 + 1))
        };
        let kind = if i % 23 == 0 {
            EntryKind::Directory
        } else {
            EntryKind::File
        };
        let tag = match i % 127 {
            0 => "-sparse-ref-Cafe\u{301}",
            1..=12 => "-common-ref-2026",
            _ => "",
        };
        let name = format!(
            "{}-{}-{i:07}{tag}.{}",
            kinds[(i * 13 + group) % kinds.len()],
            if i % 11 == 0 { "current" } else { "archive" },
            extensions[(i * 31 + group) % extensions.len()]
        );
        items.push(Item::new(root, parent, name, kind));
    }
    items.push(Item::new(
        0,
        roots[0].clone(),
        "report-spidermoon-αß.pdf".into(),
        EntryKind::File,
    ));
    items
}

fn expected(items: &[Item], needle: &str, limit: usize) -> Vec<SearchHit> {
    let needle = search_key(needle);
    let mut matches: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.key.contains(&needle))
        .collect();
    let sort_all = needle.chars().count() < 3;
    matches.sort_unstable_by(|(left_id, left), (right_id, right)| {
        let left_prefix = left.key.starts_with(&needle);
        let right_prefix = right.key.starts_with(&needle);
        right_prefix.cmp(&left_prefix).then_with(|| {
            if left_prefix && right_prefix || sort_all {
                left.key.cmp(&right.key).then_with(|| left_id.cmp(right_id))
            } else {
                left_id.cmp(right_id)
            }
        })
    });
    matches
        .into_iter()
        .take(limit)
        .map(|(_, item)| item.hit())
        .collect()
}

fn report(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    println!(
        "{label}: median {:.3} ms, max {:.3} ms",
        samples[samples.len() / 2].as_secs_f64() * 1_000.0,
        samples.last().unwrap().as_secs_f64() * 1_000.0
    );
}

#[test]
#[ignore = "synthetic release-profile index and packed-file benchmark"]
fn benchmark_index_layouts() {
    let temp = std::env::var_os("SEARCHWIZ_BENCH_DIR")
        .map_or_else(tempfile::tempdir, tempfile::tempdir_in)
        .unwrap();
    let base = temp.path().canonicalize().unwrap();
    let db = base.join("index.sqlite");
    let packed = base.join("index.packed");
    let local = base.join("local source");
    fs::create_dir(&local).unwrap();
    let remote = if cfg!(windows) {
        PathBuf::from(r"\\lab-server\Data Share\Shared workspace")
    } else {
        PathBuf::from("/mnt/Shared Data Share/Shared workspace")
    };
    let roots = [local.clone(), remote, base.join("portable source")];
    let count =
        std::env::var("SEARCHWIZ_BENCH_ENTRIES").map_or(250_000, |value| value.parse().unwrap());
    let items = fixture(&roots, count);
    let started = Instant::now();
    let mut index = Index::open(&db).unwrap();
    let tx = index.db.transaction().unwrap();
    for (root_id, root) in roots.iter().enumerate() {
        tx.execute(
            "INSERT INTO roots(id, path, entry_count) VALUES(?1, ?2, ?3)",
            params![
                root_id as i64 + 1,
                path_bytes(root),
                items.iter().filter(|item| item.root == root_id).count() as i64
            ],
        )
        .unwrap();
    }
    {
        let mut writer = EntryWriter::new(&tx).unwrap();
        for item in &items {
            writer
                .insert(
                    item.root as i64 + 1,
                    &item.parent.join(&item.name),
                    &item.key,
                    item.kind,
                )
                .unwrap();
        }
    }
    tx.commit().unwrap();
    drop(index);
    print_build("SQLite", items.len(), &db, started.elapsed());

    let started = Instant::now();
    packed::write(&packed, &items).unwrap();
    print_build("Packed", items.len(), &packed, started.elapsed());

    let mut sqlite_open = Vec::new();
    let started = Instant::now();
    let loaded = packed::Store::read(&packed).unwrap();
    println!(
        "Packed reopen: {:.3} ms",
        started.elapsed().as_secs_f64() * 1_000.0
    );
    for _ in 0..15 {
        let started = Instant::now();
        let opened = Index::open_read_only(&db).unwrap();
        sqlite_open.push(started.elapsed());
        drop(opened);
    }
    report("SQLite reopen", &mut sqlite_open);
    let index = Index::open_read_only(&db).unwrap();
    for (query, limit) in [
        ("spidermoon-α", 80),
        ("sparse-ref-Café", 80),
        ("ledger-archive", 80),
        ("common-ref", 80),
        ("qüote-absent", 80),
        ("¤", 80),
        ("é", 80),
    ] {
        let expected = expected(&items, query, limit);
        let mut sqlite = Vec::new();
        let mut other = Vec::new();
        for _ in 0..15 {
            let started = Instant::now();
            let hits = index.search(query, limit).unwrap();
            sqlite.push(started.elapsed());
            assert_eq!(hits, expected, "SQLite {query:?}");
            let started = Instant::now();
            let hits = loaded.search(query, limit);
            other.push(started.elapsed());
            assert_eq!(hits, expected, "Packed {query:?}");
        }
        report(
            &format!("SQLite {query:?} ({})", expected.len()),
            &mut sqlite,
        );
        report(
            &format!("Packed {query:?} ({})", expected.len()),
            &mut other,
        );
    }

    let mut index = Index::open(&db).unwrap();
    let cancel = AtomicBool::new(false);
    let old = local.join("delta-created.txt");
    let new = local.join("renamed-delta.txt");
    let mut samples = Vec::new();
    for _ in 0..15 {
        fs::write(&old, []).unwrap();
        assert_eq!(
            index
                .apply_file_changes(std::slice::from_ref(&old), &cancel)
                .unwrap(),
            FileChanges::Applied { changed: 1 }
        );
        fs::rename(&old, &new).unwrap();
        let started = Instant::now();
        assert_eq!(
            index
                .apply_file_changes(&[old.clone(), new.clone()], &cancel)
                .unwrap(),
            FileChanges::Applied { changed: 2 }
        );
        samples.push(started.elapsed());
        fs::remove_file(&new).unwrap();
        assert_eq!(
            index
                .apply_file_changes(std::slice::from_ref(&new), &cancel)
                .unwrap(),
            FileChanges::Applied { changed: 1 }
        );
    }
    report("SQLite two-path rename delta", &mut samples);
}

fn print_build(label: &str, count: usize, path: &Path, elapsed: Duration) {
    println!(
        "{label}: {count} entries in {:.3} s, {} bytes",
        elapsed.as_secs_f64(),
        fs::metadata(path).unwrap().len()
    );
}
