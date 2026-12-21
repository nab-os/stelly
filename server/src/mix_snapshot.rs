//! The mix library as it was last read, in a file of its own beside the
//! database: each analysis in CBOR, its embeddings as raw 16-bit floats,
//! with the time it was analysed. The database stays what is true; the file
//! only spares a start reading and parsing gigabytes of JSON out of it,
//! minutes on slow disks. An analysis the database holds at another time,
//! or that the file lacks, is read from the database as before.
//!
//! Layout, all little-endian: `MAGIC`, the library's `VERSION` (u32), the
//! count of entries (u64), then per entry its track id (i64), the length of
//! its time (u16) and the time, the length of its CBOR (u32) and the CBOR.

use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use stelly_mix::library::Track;

const MAGIC: &[u8; 8] = b"STLYMIX1";

/// Where the file for the database at `db` goes.
pub fn path_for(db: &Path) -> PathBuf {
    db.with_extension("mix.bin")
}

/// A file read: where each entry's CBOR is in it, and when it was analysed.
pub struct Snapshot {
    map: memmap2::Mmap,
    pub entries: HashMap<i64, (String, Range<usize>)>,
}

impl Snapshot {
    /// The file at `path`, if there is one of this `version`: none when it
    /// is missing or of another; an error when it is cut short or garbled.
    pub fn read(path: &Path, version: u32) -> Result<Option<Snapshot>> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("opening {}", path.display())),
        };
        // Safety: the file is only ever replaced by a rename, never written
        // in place, so what is mapped does not change under it.
        let map = unsafe { memmap2::Mmap::map(&file) }.with_context(|| format!("mapping {}", path.display()))?;
        let mut at = 0usize;
        let mut take = |n: usize| -> Result<Range<usize>> {
            if at + n > map.len() {
                bail!("{} is cut short", path.display());
            }
            at += n;
            Ok(at - n..at)
        };
        if map[take(MAGIC.len())?] != MAGIC[..] {
            bail!("{} is not a mix library snapshot", path.display());
        }
        let u32_at = |range: Range<usize>| u32::from_le_bytes(map[range].try_into().expect("four bytes"));
        if u32_at(take(4)?) != version {
            return Ok(None);
        }
        let count = u64::from_le_bytes(map[take(8)?].try_into().expect("eight bytes")) as usize;
        // Not more than the file could hold, whatever its count says.
        let mut entries = HashMap::with_capacity(count.min(map.len() / 16));
        for _ in 0..count {
            let id = i64::from_le_bytes(map[take(8)?].try_into().expect("eight bytes"));
            let stamp_len = u16::from_le_bytes(map[take(2)?].try_into().expect("two bytes")) as usize;
            let stamp = std::str::from_utf8(&map[take(stamp_len)?]).context("a time that is not text")?.to_string();
            let len = u32_at(take(4)?) as usize;
            entries.insert(id, (stamp, take(len)?));
        }
        Ok(Some(Snapshot { map, entries }))
    }

    /// The analysis kept at `range`.
    pub fn decode(&self, range: &Range<usize>) -> Result<Track> {
        ciborium::from_reader(&self.map[range.clone()]).context("an analysis in the snapshot")
    }
}

/// Writes `entries`, each a track id, when it was analysed and the analysis,
/// to `path` as a library of `version`: beside it first, then renamed over
/// it, so a reader never sees half a file.
pub fn write<'a>(path: &Path, version: u32, entries: &[(i64, &'a str, &'a Track)]) -> Result<()> {
    // Its own, so a write never shares a file with another, nor with what
    // a reader has mapped once it is renamed.
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let staging = path.with_extension(format!("{}-{stamp}.part", std::process::id()));
    // What a write cut short left, gigabytes each: one at a time is
    // written, so none is under way.
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        let left = format!("{}.", name.trim_end_matches(".bin"));
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let other = entry.file_name();
            let other = other.to_string_lossy();
            if other.starts_with(&left) && other.ends_with(".part") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let written = write_to(&staging, version, entries);
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written?;
    std::fs::rename(&staging, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

fn write_to(staging: &Path, version: u32, entries: &[(i64, &str, &Track)]) -> Result<()> {
    let file = std::fs::File::create(staging).with_context(|| format!("creating {}", staging.display()))?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    out.write_all(MAGIC)?;
    out.write_all(&version.to_le_bytes())?;
    out.write_all(&(entries.len() as u64).to_le_bytes())?;
    let mut cbor = Vec::new();
    for (id, stamp, track) in entries {
        cbor.clear();
        ciborium::into_writer(track, &mut cbor).context("encoding an analysis")?;
        let stamp_len = u16::try_from(stamp.len()).context("a time too long")?;
        let len = u32::try_from(cbor.len()).context("an analysis over 4 GB")?;
        out.write_all(&id.to_le_bytes())?;
        out.write_all(&stamp_len.to_le_bytes())?;
        out.write_all(stamp.as_bytes())?;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(&cbor)?;
    }
    let file = out.into_inner().map_err(|err| err.into_error())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        // The smallest analysis there is, its embeddings the part that changes
        // form between JSON and CBOR.
        let mut track: Track = serde_json::from_str(include_str!("../tests/one-mix-entry.json")).expect("an entry");
        track.segments[0].embedding = (0..512).map(|i| (i as f32 / 512.0) - 0.5).collect();
        track
    }

    #[test]
    fn a_snapshot_reads_back_what_was_written() {
        let dir = std::env::temp_dir().join(format!("stelly-snapshot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = path_for(&dir.join("stelly.db"));
        let one = track();
        write(&path, 7, &[(42, "2026-12-20T20:00:00Z", &one), (43, "then", &one)]).unwrap();
        let read = Snapshot::read(&path, 7).unwrap().expect("a snapshot");
        assert_eq!(read.entries.len(), 2);
        let (stamp, range) = &read.entries[&42];
        assert_eq!(stamp, "2026-12-20T20:00:00Z");
        let back = read.decode(range).unwrap();
        // Through 16-bit floats, as the JSON keeps them too.
        let json: Track = serde_json::from_str(&serde_json::to_string(&one).unwrap()).unwrap();
        assert_eq!(back.segments[0].embedding, json.segments[0].embedding);
        assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&json).unwrap());
        // A write cut short before is cleared by the next.
        let stale = path.with_extension("1-2.part");
        std::fs::write(&stale, b"half").unwrap();
        write(&path, 7, &[(42, "2026-12-20T20:00:00Z", &one)]).unwrap();
        assert!(!stale.exists());
        write(&path, 7, &[(42, "2026-12-20T20:00:00Z", &one), (43, "then", &one)]).unwrap();
        // Another version of the library: as if there were none.
        assert!(Snapshot::read(&path, 8).unwrap().is_none());
        assert!(Snapshot::read(&dir.join("none.bin"), 7).unwrap().is_none());
        // Cut short: an error, not a library.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
        assert!(Snapshot::read(&path, 7).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
