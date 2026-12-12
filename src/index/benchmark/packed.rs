use super::{EntryKind, Item, SearchHit, path_bytes, search_key};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8] = b"SWZP01";

// Test-only format with one dictionary entry per parent, packed varints,
// and one row per name. The order of rows is the stable insertion order.
pub(super) fn write(path: &Path, items: &[Item]) -> Result<()> {
    let file = File::create(path)?;
    let mut output = BufWriter::with_capacity(64 * 1024, &file);
    let mut lookup = HashMap::new();
    let mut parents = Vec::new();
    let ids: Vec<_> = items
        .iter()
        .map(|item| {
            *lookup.entry(item.parent.as_path()).or_insert_with(|| {
                let id = parents.len();
                parents.push(item.parent.as_path());
                id
            })
        })
        .collect();
    output.write_all(MAGIC)?;
    write_int(&mut output, parents.len())?;
    for parent in parents {
        write_bytes(&mut output, &path_bytes(parent))?;
    }
    write_int(&mut output, items.len())?;
    for (item, parent) in items.iter().zip(ids) {
        write_int(&mut output, parent * 4 + item.kind as usize)?;
        write_bytes(&mut output, &path_bytes(Path::new(&item.name)))?;
        write_bytes(&mut output, item.key.as_bytes())?;
    }
    output.flush()?;
    file.sync_all()
}

struct Entry {
    parent: usize,
    kind: EntryKind,
    leaf: PathBuf,
    key: String,
}

pub(super) struct Store {
    parents: Vec<PathBuf>,
    entries: Vec<Entry>,
    sorted: Vec<usize>,
}

impl Store {
    pub(super) fn read(path: &Path) -> Result<Self> {
        let mut reader = BufReader::with_capacity(64 * 1024, File::open(path)?);
        let mut header = [0; 6];
        reader.read_exact(&mut header)?;
        if header != MAGIC {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Invalid packed index header",
            ));
        }
        let parents = (0..read_int(&mut reader)?)
            .map(|_| read_path(&mut reader))
            .collect::<Result<Vec<_>>>()?;
        let count = read_int(&mut reader)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let raw = read_int(&mut reader)?;
            let parent = raw / 4;
            let kind = [
                EntryKind::File,
                EntryKind::Directory,
                EntryKind::Symlink,
                EntryKind::Other,
            ][raw % 4];
            let leaf = read_path(&mut reader)?;
            let key = String::from_utf8(read_bytes(&mut reader)?).map_err(Error::other)?;
            entries.push(Entry {
                parent,
                kind,
                leaf,
                key,
            });
        }
        let mut sorted: Vec<usize> = (0..entries.len()).collect();
        sorted.sort_unstable_by(|&a, &b| entries[a].key.cmp(&entries[b].key).then(a.cmp(&b)));
        Ok(Self {
            parents,
            entries,
            sorted,
        })
    }

    pub(super) fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let needle = search_key(query);
        let first = self
            .sorted
            .partition_point(|&i| self.entries[i].key < needle);
        let mut found = Vec::new();
        for &id in &self.sorted[first..] {
            let entry = &self.entries[id];
            if found.len() == limit || !entry.key.starts_with(&needle) {
                break;
            }
            found.push(self.hit(entry));
        }
        if found.len() < limit {
            let candidates: &mut dyn Iterator<Item = &Entry> = if needle.chars().count() < 3 {
                &mut self.sorted.iter().map(|&id| &self.entries[id])
            } else {
                &mut self.entries.iter()
            };
            found.extend(
                candidates
                    .filter(|entry| entry.key.find(&needle).is_some_and(|offset| offset > 0))
                    .take(limit - found.len())
                    .map(|entry| self.hit(entry)),
            );
        }
        found
    }

    fn hit(&self, entry: &Entry) -> SearchHit {
        SearchHit {
            path: self.parents[entry.parent].join(&entry.leaf),
            kind: entry.kind,
        }
    }
}

fn write_int(writer: &mut impl Write, mut value: usize) -> Result<()> {
    while value >= 128 {
        writer.write_all(&[value as u8 | 0x80])?;
        value >>= 7;
    }
    writer.write_all(&[value as u8])
}

fn read_int(reader: &mut impl Read) -> Result<usize> {
    let mut value = 0;
    for shift in (0..usize::BITS).step_by(7) {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        value |= usize::from(byte[0] & 0x7f) << shift;
        if byte[0] < 128 {
            return Ok(value);
        }
    }
    Err(Error::new(
        ErrorKind::InvalidData,
        "Invalid packed index integer",
    ))
}

fn write_bytes(writer: &mut impl Write, bytes: &[u8]) -> Result<()> {
    write_int(writer, bytes.len())?;
    writer.write_all(bytes)
}

fn read_bytes(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut bytes = vec![0; read_int(reader)?];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(unix)]
fn read_path(reader: &mut impl Read) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Ok(std::ffi::OsString::from_vec(read_bytes(reader)?).into())
}

#[cfg(windows)]
fn read_path(reader: &mut impl Read) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let bytes = read_bytes(reader)?;
    let (pairs, rem) = bytes.as_chunks::<2>();
    if !rem.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Invalid packed index path",
        ));
    }
    let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    Ok(std::ffi::OsString::from_wide(&wide).into())
}
