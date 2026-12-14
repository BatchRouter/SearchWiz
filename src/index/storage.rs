use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OpenFlags, Transaction};

use super::{
    APPLICATION_ID, ENTRY_SCHEMA, Index, IndexError, SCHEMA_VERSION, check_cancel, database_path,
    database_version, native_path, wal,
};

#[cfg(test)]
const LEGACY_PATH_LOOKUP_SCHEMA: &str = "
    CREATE INDEX entries_by_path_key ON entries(findwiz_path_key(path));
    CREATE TRIGGER unique_path_at_insert BEFORE INSERT ON entries
    WHEN EXISTS(
        SELECT 1 FROM entries
        WHERE findwiz_path_key(path)=findwiz_path_key(NEW.path) AND path=NEW.path
    )
    BEGIN SELECT RAISE(ABORT, 'Duplicate indexed path'); END;
    CREATE TRIGGER unique_path_at_update BEFORE UPDATE OF path ON entries
    WHEN EXISTS(
        SELECT 1 FROM entries
        WHERE findwiz_path_key(path)=findwiz_path_key(NEW.path) AND path=NEW.path AND id<>OLD.id
    )
    BEGIN SELECT RAISE(ABORT, 'Duplicate indexed path'); END;
";

#[cfg(test)]
const LEGACY_ENTRY_SCHEMA: &str = "
    CREATE TABLE entries (
        id INTEGER PRIMARY KEY,
        root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
        path BLOB NOT NULL,
        search_key TEXT NOT NULL,
        kind INTEGER NOT NULL
    );
    CREATE INDEX entries_by_root ON entries(root_id);
    CREATE INDEX entries_by_name ON entries(search_key);
    CREATE VIRTUAL TABLE name_search USING fts5(
        search_key, content='entries', content_rowid='id', tokenize='trigram case_sensitive 1'
    );
";

pub(super) fn register_legacy_functions(db: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    db.create_scalar_function("findwiz_path_key", 1, flags, |context| {
        let path = context_blob(context)?;
        Ok(path_key(path))
    })?;
    db.create_scalar_function("searchwiz_parent", 1, flags, |context| {
        let (parent, _) = split_legacy_path(context)?;
        Ok(parent.to_vec())
    })?;
    db.create_scalar_function("searchwiz_leaf", 1, flags, |context| {
        let (_, leaf) = split_legacy_path(context)?;
        Ok(leaf.to_vec())
    })?;
    Ok(())
}

fn context_blob<'a>(context: &'a rusqlite::functions::Context<'_>) -> rusqlite::Result<&'a [u8]> {
    context
        .get_raw(0)
        .as_blob()
        .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
}

fn split_legacy_path<'a>(
    context: &'a rusqlite::functions::Context<'_>,
) -> rusqlite::Result<(&'a [u8], &'a [u8])> {
    native_path::split(context_blob(context)?)
        .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
}

// FNV-1a over the stored native path bytes. The encoding and function are
// part of the schema. Every lookup still checks the exact path blob.
fn path_key(path: &[u8]) -> i64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in path {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash as i64
}

pub(super) fn upgrade_legacy(tx: Transaction<'_>, database: &Path) -> Result<(), IndexError> {
    let upgrade = || -> rusqlite::Result<()> {
        tx.execute_batch(
            "DROP TABLE name_search;
             DROP INDEX entries_by_root;
             DROP INDEX entries_by_name;
             DROP INDEX IF EXISTS entries_by_path;
             DROP INDEX IF EXISTS entries_by_path_key;
             DROP TRIGGER IF EXISTS unique_path_at_insert;
             DROP TRIGGER IF EXISTS unique_path_at_update;
             ALTER TABLE entries RENAME TO entries_legacy;",
        )?;
        tx.execute_batch(ENTRY_SCHEMA)?;
        // Fill the lookup tables incrementally. This lets SQLite reuse pages
        // from the old indexes and avoids a database-sized temporary sort.
        tx.execute_batch(
            "INSERT OR IGNORE INTO path_parents(path)
             SELECT searchwiz_parent(path) FROM entries_legacy;
             INSERT INTO entries(id, root_id, parent_id, path, search_key, kind)
             SELECT old.id, old.root_id, p.id, searchwiz_leaf(old.path), old.search_key, old.kind
             FROM entries_legacy old CROSS JOIN path_parents p ON p.path=searchwiz_parent(old.path);
             DROP TABLE entries_legacy;
             INSERT INTO name_search(name_search) VALUES('rebuild');",
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()
    };
    upgrade().map_err(|error| {
        if error.sqlite_error_code() != Some(rusqlite::ErrorCode::DiskFull) {
            return error.into();
        }
        IndexError::DatabasePath {
            path: database.to_owned(),
            source: io::Error::new(
                io::ErrorKind::StorageFull,
                "The index upgrade needs more free space. Free space or choose an index folder on another drive.",
            ),
        }
    })
}

pub(super) fn reclaim_after_upgrade(db: &Connection, database: &Path) {
    // The upgrade has already committed. A reader pinning the WAL or an
    // unavailable temp volume can defer compaction while search stays usable.
    if wal::checkpoint(db)
        && can_vacuum(db, database) == Some(true)
        && db.execute_batch("VACUUM").is_ok()
    {
        wal::checkpoint(db);
    }
}

fn can_vacuum(db: &Connection, database: &Path) -> Option<bool> {
    let metric = |name| {
        db.pragma_query_value(None, name, |row| row.get::<_, i64>(0))
            .ok()
            .and_then(|value| u64::try_from(value).ok())
    };
    let free_pages = metric("freelist_count")?;
    if free_pages == 0 {
        return Some(false);
    }
    // Reserve room for SQLite's temporary database and the transaction's
    // published pages even when both are on the same volume.
    let headroom = metric("page_count")?
        .saturating_mul(metric("page_size")?)
        .saturating_mul(2);
    let index_dir = database.parent()?;
    #[cfg(unix)]
    let temp_dir = std::env::var_os("SQLITE_TMPDIR")
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    #[cfg(not(unix))]
    let temp_dir = std::env::temp_dir();
    Some(
        fs2::available_space(index_dir).ok()? >= headroom
            && fs2::available_space(temp_dir).ok()? >= headroom,
    )
}

impl Index {
    /// Write a compact copy of the current snapshot to a new file.
    ///
    /// Older indexes are upgraded in temporary storage beside the destination.
    /// The source database can be opened read-only and stays unchanged.
    pub fn compact_into(&mut self, path: &Path, cancel: Arc<AtomicBool>) -> Result<(), IndexError> {
        check_cancel(&cancel)?;
        if path == Path::new(":memory:") {
            return Err(IndexError::DatabasePath {
                path: path.to_owned(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "Expected a destination file"),
            });
        }
        let destination = database_path(path)?;
        let path_error = |source| IndexError::DatabasePath {
            path: destination.clone(),
            source,
        };
        match std::fs::symlink_metadata(&destination) {
            Ok(_) => {
                return Err(path_error(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "The compacted index destination already exists",
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(path_error(error)),
        }
        let parent = destination
            .parent()
            .ok_or_else(|| path_error(io::Error::other("Expected a destination folder")))?;
        let staging = tempfile::Builder::new()
            .prefix(".searchwiz-compact-")
            .tempdir_in(parent)
            .map_err(path_error)?;
        let output = tempfile::NamedTempFile::new_in(&staging)
            .map_err(path_error)?
            .into_temp_path();
        if matches!(database_version(&self.db)?, (APPLICATION_ID, 1 | 2)) {
            let original = staging.path().join("original.sqlite");
            copy_legacy_pages(&self.db, &original, &cancel)?;
            let mut upgraded = Self::open_existing(&original)?;
            vacuum_copy(&mut upgraded.db, &output, Arc::clone(&cancel))?;
        } else {
            vacuum_copy(&mut self.db, &output, Arc::clone(&cancel))?;
        }
        let check = Self::open_read_only(&output)?;
        if database_version(&check.db)? != (APPLICATION_ID, SCHEMA_VERSION) {
            return Err(IndexError::UnsupportedDatabase);
        }
        check.stats()?;
        drop(check);
        check_cancel(&cancel)?;
        output
            .persist_noclobber(&destination)
            .map_err(|error| path_error(error.error))?;
        Ok(())
    }

    /// Reclaim unused pages without changing the configured database path.
    pub(crate) fn compact_in_place(&mut self, cancel: Arc<AtomicBool>) -> Result<(), IndexError> {
        run_vacuum(&mut self.db, cancel, |db| db.execute_batch("VACUUM"))?;
        wal::checkpoint(&self.db);
        Ok(())
    }
}

fn copy_legacy_pages(db: &Connection, path: &Path, cancel: &AtomicBool) -> Result<(), IndexError> {
    check_cancel(cancel)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let mut staged = Connection::open_with_flags(path, flags)?;
    // Keep a consistent source snapshot between page batches. For a database
    // in WAL mode, this includes committed pages still in the WAL.
    let snapshot = db.unchecked_transaction()?;
    snapshot.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
    let backup = Backup::new(&snapshot, &mut staged)?;
    finish_backup(&backup, cancel)
}

fn finish_backup(backup: &Backup<'_, '_>, cancel: &AtomicBool) -> Result<(), IndexError> {
    let mut busy_attempts = 0;
    loop {
        check_cancel(cancel)?;
        let step = backup.step(4_096)?;
        if step == StepResult::Done {
            return check_cancel(cancel);
        }
        if step == StepResult::More {
            busy_attempts = 0;
            continue;
        }
        busy_attempts += 1;
        if busy_attempts == 20 {
            let code = if step == StepResult::Locked {
                rusqlite::ffi::SQLITE_LOCKED
            } else {
                rusqlite::ffi::SQLITE_BUSY
            };
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                Some("The source index is busy. Try moving the index again.".into()),
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn vacuum_copy(
    db: &mut Connection,
    path: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<(), IndexError> {
    #[cfg(unix)]
    let destination = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes()
    };
    #[cfg(not(unix))]
    let destination = path.to_str().ok_or_else(|| IndexError::DatabasePath {
        path: path.to_owned(),
        source: io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a Unicode database path",
        ),
    })?;
    run_vacuum(db, cancel, |db| {
        db.execute("VACUUM INTO CAST(?1 AS TEXT)", [destination])?;
        Ok(())
    })
}

fn run_vacuum(
    db: &mut Connection,
    cancel: Arc<AtomicBool>,
    vacuum: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> Result<(), IndexError> {
    check_cancel(&cancel)?;
    let interrupted = Arc::clone(&cancel);
    db.progress_handler(16_384, Some(move || interrupted.load(Ordering::Relaxed)))?;
    let result = vacuum(db);
    let reset = db.progress_handler(0, None::<fn() -> bool>);
    check_cancel(&cancel)?;
    result?;
    reset?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{EntryKind, SCHEMA, SEARCH_BATCH, SearchHit, path_bytes, search_key};
    use rusqlite::params;

    fn write_legacy(path: &Path, root: &Path, files: usize, version: i32) {
        let mut db = Connection::open(path).unwrap();
        register_legacy_functions(&db).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(LEGACY_ENTRY_SCHEMA).unwrap();
        if version == 1 {
            db.execute("CREATE UNIQUE INDEX entries_by_path ON entries(path)", [])
                .unwrap();
        } else {
            db.execute_batch(LEGACY_PATH_LOOKUP_SCHEMA).unwrap();
        }
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute(
            "INSERT INTO roots(path, entry_count) VALUES(?1, ?2)",
            params![path_bytes(root), files as i64],
        )
        .unwrap();
        for i in 0..files {
            let name = format!("Café – projected amounts {i:04}.csv");
            let path = root
                .join("Workspace/January/Multi-year sales reports/Customer files")
                .join(format!("{:04}", i / 32))
                .join(&name);
            insert_legacy_entry(&tx, &path, &search_key(&name), EntryKind::File);
        }
        tx.commit().unwrap();
    }

    fn insert_legacy_entry(db: &Connection, path: &Path, key: &str, kind: EntryKind) {
        db.execute(
            "INSERT INTO entries(root_id, path, search_key, kind) VALUES(1, ?1, ?2, ?3)",
            params![path_bytes(path), key, kind as i64],
        )
        .unwrap();
        db.execute(
            "INSERT INTO name_search(rowid, search_key) VALUES(?1, ?2)",
            params![db.last_insert_rowid(), key],
        )
        .unwrap();
    }

    #[test]
    fn legacy_readers_and_upgraded_writers_use_the_same_paths_and_search_results() {
        for version in [1, 2] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("old.sqlite");
            let root = dir.path().join("root");
            write_legacy(&db_path, &root, 16, version);
            let reader = Index::open_read_only(&db_path).unwrap();
            let hits = reader.search("projected amounts", 50).unwrap();
            assert_eq!(hits.len(), 16);
            assert!(reader.contains_path(&hits[0].path).unwrap());
            assert_eq!(
                database_version(&reader.db).unwrap(),
                (APPLICATION_ID, version)
            );

            let writer = Index::open(&db_path).unwrap();
            assert_eq!(
                database_version(&writer.db).unwrap(),
                (APPLICATION_ID, SCHEMA_VERSION)
            );
            assert_eq!(reader.search("projected amounts", 50).unwrap(), hits);
            assert!(reader.contains_path(&hits[0].path).unwrap());
            assert_eq!(reader.search("é", 50).unwrap(), hits);
        }
    }

    #[test]
    fn kind_filter_applies_before_limits_in_legacy_and_compact_searches() {
        for version in [1, 2] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("old.sqlite");
            let root = dir.path().join("root");
            write_legacy(&db_path, &root, 0, version);
            let mut db = Connection::open(&db_path).unwrap();
            register_legacy_functions(&db).unwrap();
            let tx = db.transaction().unwrap();
            for (name, kind) in [
                ("Café", EntryKind::File),
                ("Café-link", EntryKind::Symlink),
                ("Café-folder", EntryKind::Directory),
                ("a-Café.txt", EntryKind::File),
                ("z-Café-folder", EntryKind::Directory),
                ("\u{10ffff}-a.txt", EntryKind::File),
                ("\u{10ffff}-z-folder", EntryKind::Directory),
                ("zz-ς-folder", EntryKind::Directory),
            ] {
                insert_legacy_entry(&tx, &root.join(name), &search_key(name), kind);
            }
            // Put a short-query directory hit past a full window of matching files.
            for i in 0..SEARCH_BATCH {
                let name = format!("a-Σ-{i:04}.txt");
                insert_legacy_entry(&tx, &root.join(&name), &search_key(&name), EntryKind::File);
            }
            tx.execute(
                "UPDATE roots SET entry_count=(SELECT count(*) FROM entries)",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
            drop(db);

            let reader = Index::open_read_only(&db_path).unwrap();
            assert_eq!(database_version(&reader.db).unwrap().1, version);
            assert_kind_filter_results(&reader, &root);

            let writer = Index::open(&db_path).unwrap();
            assert_eq!(database_version(&writer.db).unwrap().1, SCHEMA_VERSION);
            assert_kind_filter_results(&reader, &root);
            assert_kind_filter_results(&writer, &root);
        }
    }

    fn assert_kind_filter_results(index: &Index, root: &Path) {
        let cancel = AtomicBool::new(false);
        let expected = |name, kind| SearchHit {
            path: root.join(name),
            kind,
        };
        let search = |query, limit, kind| {
            index
                .search_kind_cancellable(query, limit, &cancel, kind)
                .unwrap()
        };
        let directory = Some(EntryKind::Directory);
        let prefix = expected("Café-folder", EntryKind::Directory);
        assert_eq!(search("CAFE\u{301}", 1, directory), [prefix.clone()]);
        assert_eq!(
            search("CAFE\u{301}", 2, directory),
            [prefix, expected("z-Café-folder", EntryKind::Directory)]
        );
        assert_eq!(
            search("CAFE\u{301}", 3, Some(EntryKind::File)),
            [
                expected("Café", EntryKind::File),
                expected("a-Café.txt", EntryKind::File)
            ]
        );
        assert_eq!(search("Café", 5, None), index.search("Café", 5).unwrap());
        assert_eq!(
            search("\u{10ffff}", 1, directory),
            [expected("\u{10ffff}-z-folder", EntryKind::Directory)]
        );
        assert_eq!(
            search("σ", 1, directory),
            [expected("zz-ς-folder", EntryKind::Directory)]
        );
        assert!(search("σ", 1, Some(EntryKind::Other)).is_empty());
        assert!(matches!(
            index.search_kind_cancellable("Café", 1, &AtomicBool::new(true), directory),
            Err(IndexError::Cancelled)
        ));
    }

    #[test]
    fn failed_upgrade_rolls_back_the_previous_schema_and_postings() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("old.sqlite");
        write_legacy(&db_path, &dir.path().join("root"), 16, 2);
        let old = Connection::open(&db_path).unwrap();
        register_legacy_functions(&old).unwrap();
        old.pragma_update(None, "foreign_keys", false).unwrap();
        old.execute("UPDATE entries SET root_id=50 WHERE id=1", [])
            .unwrap();
        drop(old);
        let before = Index::open_read_only(&db_path)
            .unwrap()
            .search("projected", 50)
            .unwrap();
        assert!(Index::open(&db_path).is_err());
        let reader = Index::open_read_only(&db_path).unwrap();
        assert_eq!(database_version(&reader.db).unwrap(), (APPLICATION_ID, 2));
        assert_eq!(reader.search("projected", 50).unwrap(), before);
    }

    #[test]
    fn upgraded_index_compacts_in_place_with_an_existing_reader() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("old.sqlite");
        let auto_path = dir.path().join("auto.sqlite");
        write_legacy(&db_path, &dir.path().join("root"), 1024, 2);
        let original = std::fs::metadata(&db_path).unwrap().len();
        std::fs::copy(&db_path, &auto_path).unwrap();
        let automatic = Index::open(&auto_path).unwrap();
        let auto_bytes = std::fs::metadata(&auto_path).unwrap().len();
        let reader = Index::open_read_only(&db_path).unwrap();
        let expected = reader.search("projected", 30).unwrap();
        // Match an already active v2 database which readers can keep open.
        drop(reader);
        let db = Connection::open(&db_path).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        drop(db);
        let reader = Index::open_read_only(&db_path).unwrap();
        let mut writer = Index::open_existing(&db_path).unwrap();
        assert!(wal::checkpoint(&writer.db));
        let before = std::fs::metadata(&db_path).unwrap().len();
        writer
            .compact_in_place(Arc::new(AtomicBool::new(false)))
            .unwrap();
        let compacted = std::fs::metadata(&db_path).unwrap().len();
        println!(
            "v2 {original} bytes, migrated {before} bytes, automatic {auto_bytes} bytes, explicit {compacted} bytes"
        );
        assert!(compacted < before);
        assert_eq!(compacted, auto_bytes);
        assert_eq!(automatic.search("projected", 30).unwrap(), expected);
        assert_eq!(reader.search("projected", 30).unwrap(), expected);
        assert_eq!(writer.stats().unwrap(), reader.stats().unwrap());
    }

    #[test]
    fn a_legacy_snapshot_can_pin_the_wal_through_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("old.sqlite");
        write_legacy(&db_path, &dir.path().join("root"), 128, 2);
        let db = Connection::open(&db_path).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        drop(db);
        let reader = Index::open_read_only(&db_path).unwrap();
        let snapshot = reader.db.unchecked_transaction().unwrap();
        assert_eq!(database_version(&snapshot).unwrap(), (APPLICATION_ID, 2));
        let writer = Index::open(&db_path).unwrap();
        assert_eq!(
            database_version(&writer.db).unwrap(),
            (APPLICATION_ID, SCHEMA_VERSION)
        );
        assert_eq!(database_version(&snapshot).unwrap(), (APPLICATION_ID, 2));
        assert!(std::fs::metadata(wal::path(&db_path)).unwrap().len() > 0);
        assert_eq!(writer.search("projected", 200).unwrap().len(), 128);
        snapshot.commit().unwrap();
        assert_eq!(reader.search("projected", 200).unwrap().len(), 128);
    }

    #[test]
    fn compact_trigrams_require_the_full_literal_and_keep_the_exact_native_path() {
        let index = Index::open(Path::new(":memory:")).unwrap();
        let query = "abc--déf--ghi";
        let key = search_key(query);
        let starts: Vec<_> = key
            .char_indices()
            .map(|(i, _)| i)
            .chain([key.len()])
            .collect();
        let last = starts.len() - 4;
        let unrelated = [last, last / 2, 0]
            .map(|i| &key[starts[i]..starts[i + 3]])
            .join("--");
        #[cfg(windows)]
        let root = Path::new(r"\\?\UNC\server\Shared Photos\Café");
        #[cfg(not(windows))]
        let root = Path::new("/mnt/net/Shared Photos/Café");
        let mut name = std::ffi::OsString::from(format!("entry-{query}"));
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            name.push(std::ffi::OsString::from_wide(&[0xD800]));
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            name.push(std::ffi::OsString::from_vec(vec![0xff]));
        }
        let expected = root.join(name);
        index
            .db
            .execute("INSERT INTO roots(path) VALUES(?1)", [path_bytes(root)])
            .unwrap();
        let mut writer = crate::index::EntryWriter::new(&index.db).unwrap();
        for path in [root.join(format!("entry-{unrelated}")), expected.clone()] {
            let key = search_key(&path.file_name().unwrap().to_string_lossy());
            writer
                .insert(1, &path, &key, crate::index::EntryKind::File)
                .unwrap();
        }
        let actual = index.search(query, 10).unwrap();
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].path.as_os_str(), expected.as_os_str());
        assert!(index.contains_path(&expected).unwrap());
    }

    #[test]
    fn exact_duplicate_leaves_fail_within_the_same_parent() {
        let index = Index::open(Path::new(":memory:")).unwrap();
        index
            .db
            .execute("INSERT INTO roots(path) VALUES(?1)", [b"root".as_slice()])
            .unwrap();
        let mut writer = crate::index::EntryWriter::new(&index.db).unwrap();
        for path in [
            Path::new("one/name"),
            Path::new("two/name"),
            Path::new("two/Name"),
        ] {
            writer
                .insert(1, path, "name", crate::index::EntryKind::File)
                .unwrap();
            assert!(index.contains_path(path).unwrap());
        }
        assert!(
            writer
                .insert(
                    1,
                    Path::new("two/name"),
                    "name",
                    crate::index::EntryKind::File
                )
                .is_err()
        );
    }

    #[test]
    fn legacy_copy_can_cancel_after_writing_a_page_batch() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old.sqlite");
        let staging = dir.path().join("staging.sqlite");
        write_legacy(&source, &dir.path().join("root"), 512, 1);
        let source = Index::open_read_only(&source).unwrap();
        let mut staged = Connection::open(staging).unwrap();
        let backup = Backup::new(&source.db, &mut staged).unwrap();
        assert_eq!(backup.step(1).unwrap(), StepResult::More);
        assert!(backup.progress().remaining < backup.progress().pagecount);
        assert!(matches!(
            finish_backup(&backup, &AtomicBool::new(true)),
            Err(IndexError::Cancelled)
        ));
        drop(backup);
        assert_eq!(database_version(&staged).unwrap(), (0, 0));
    }

    #[test]
    fn compact_copy_reclaims_space_and_keeps_v1_source_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old.sqlite");
        #[cfg(target_os = "linux")]
        let output = {
            use std::os::unix::ffi::OsStringExt;
            let folder = dir
                .path()
                .join(std::ffi::OsString::from_vec(b"raw-name-\xff".to_vec()));
            std::fs::create_dir(&folder).unwrap();
            folder.join("compact.sqlite")
        };
        #[cfg(not(target_os = "linux"))]
        let output = {
            let folder = dir.path().join("Café — index");
            std::fs::create_dir(&folder).unwrap();
            folder.join("compact.sqlite")
        };
        let cancelled = dir.path().join("cancelled.sqlite");
        let root = dir.path().join("root");
        write_legacy(&source, &root, 512, 1);
        let mut writer = Connection::open(&source).unwrap();
        writer.pragma_update(None, "journal_mode", "WAL").unwrap();
        writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        let before = std::fs::read(&source).unwrap();
        let wal_entry = root.join("committed-σ-in-WAL.txt");
        let tx = writer.transaction().unwrap();
        insert_legacy_entry(&tx, &wal_entry, "committed-σ-in-wal.txt", EntryKind::File);
        tx.execute("UPDATE roots SET entry_count=entry_count+1", [])
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), before);
        let mut reader = Index::open_read_only(&source).unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        assert!(matches!(
            reader.compact_into(&cancelled, Arc::clone(&cancel)),
            Err(IndexError::Cancelled)
        ));
        assert!(!cancelled.exists());

        cancel.store(false, Ordering::Relaxed);
        reader.compact_into(&output, Arc::clone(&cancel)).unwrap();
        assert!(reader.compact_into(&output, cancel).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), before);
        assert!(std::fs::metadata(&output).unwrap().len() < before.len() as u64);
        let compact = Index::open_read_only(&output).unwrap();
        assert_eq!(
            database_version(&compact.db).unwrap(),
            (APPLICATION_ID, SCHEMA_VERSION)
        );
        assert_eq!(compact.stats().unwrap(), reader.stats().unwrap());
        assert!(compact.contains_path(&wal_entry).unwrap());
        assert_eq!(compact.search("committed-σ", 1).unwrap()[0].path, wal_entry);
        assert_eq!(
            compact.search("projected amounts 0023", 50).unwrap(),
            reader.search("projected amounts 0023", 50).unwrap()
        );
    }
}
