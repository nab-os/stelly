//! Sets kept on this device, to play with no network: the audio of each of a
//! set's runs, as the server rendered it, and what starting the set loads.
//!
//! A set is a handful of streams hours long, each named by a key that stands
//! for exactly what is in it, so a copy is those files, and a set edited
//! since needs only the runs that changed. A track that plays alone, between
//! two cuts, is kept as the provider gives it.
//!
//! The player is a webview's audio element, which seeks reliably only in
//! something it reads over HTTP: the files are served to it by a listener on
//! this machine's own loopback, under a path nothing else knows.

use crate::api::MixRender;
use crate::backend::backend;
use crate::session::{GroupKind, Playing, SetPiece};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use stelly_core::sets::SetDoc;

/// What one kept file is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum What {
    /// A render, by its key.
    Mix(String),
    /// A track on its own.
    Track(i64),
}

impl What {
    fn file(&self) -> String {
        match self {
            // A key is the server's: letters and digits, and nothing that
            // could name a file elsewhere if it ever were not.
            What::Mix(key) => format!("mix-{}", key.chars().filter(char::is_ascii_alphanumeric).collect::<String>()),
            What::Track(id) => format!("track-{id}"),
        }
    }
}

/// A set as it is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub doc: SetDoc,
    pub playing: Playing,
    pub pieces: Vec<SetPiece>,
    /// Its files, each with its size.
    pub files: Vec<(What, u64)>,
}

impl Kept {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|(_, bytes)| bytes).sum()
    }

    /// How many of the set's tracks it holds, of those that play. All of
    /// them, but in a copy an older app made while the set was on, which
    /// left out what the clock had passed.
    pub fn holds(&self) -> (usize, usize) {
        let held: HashSet<i64> = self.pieces.iter().flat_map(|piece| &piece.tracks).map(|track| track.id).collect();
        let playing = self.doc.tracks.iter().filter(|row| !self.doc.gone.contains(&row.id));
        playing.fold((0, 0), |(there, all), row| (there + usize::from(held.contains(&row.id)), all + 1))
    }

    pub fn is_whole(&self) -> bool {
        let (there, all) = self.holds();
        there == all
    }
}

/// What is kept, read from the disk the first time, for one pairing.
type Held = Option<(PathBuf, BTreeMap<i64, Kept>)>;
static KEPT: Mutex<Held> = Mutex::new(None);

/// Per pairing, as the cache is: the ids are the server's.
fn folder() -> PathBuf {
    crate::client_data_dir().join("offline").join(backend().cache_key())
}

fn kept() -> MutexGuard<'static, Held> {
    let mut held = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let folder = folder();
    if held.as_ref().is_none_or(|(of, _)| *of != folder) {
        let sets = std::fs::read(folder.join("index.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        *held = Some((folder, sets));
    }
    held
}

/// Every set kept, those with all their files only.
pub fn all() -> Vec<Kept> {
    kept().as_ref().map(|(_, sets)| sets.values().cloned().collect()).unwrap_or_default()
}

pub fn of(set: i64) -> Option<Kept> {
    kept().as_ref()?.1.get(&set).cloned()
}

/// Write down what is kept, then drop the files nothing is made of any more.
fn put(change: impl FnOnce(&mut BTreeMap<i64, Kept>)) -> Result<()> {
    let mut held = kept();
    let (folder, sets) = held.as_mut().expect("just read");
    change(sets);
    std::fs::create_dir_all(&*folder)?;
    let staging = folder.join("index.partial");
    std::fs::write(&staging, serde_json::to_vec(sets)?).context("writing what is kept")?;
    std::fs::rename(&staging, folder.join("index.json"))?;
    let used: HashSet<String> = sets.values().flat_map(|set| set.files.iter().map(|(what, _)| what.file())).collect();
    for entry in std::fs::read_dir(&*folder)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name.starts_with("mix-") || name.starts_with("track-")) && !name.ends_with(".part") && !used.contains(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Forget set `set` and the files only it used.
pub fn remove(set: i64) -> Result<()> {
    put(|sets| {
        sets.remove(&set);
    })
}

/// What a set of these pieces needs on the disk, each once: its render for a
/// piece that is a mix, its tracks for one that is not.
fn needs(pieces: &[SetPiece]) -> Vec<What> {
    let mut seen = HashSet::new();
    pieces
        .iter()
        .flat_map(|piece| match &piece.kind {
            Some(GroupKind::Mix(mix)) => vec![What::Mix(mix.key.clone())],
            _ => piece.tracks.iter().map(|track| What::Track(track.id)).collect(),
        })
        .filter(|what| seen.insert(what.clone()))
        .collect()
}

/// Keep set `doc`, which starting loads as `pieces`: what it needs and the
/// disk lacks is fetched, `progress` told how much of it there is, 0..1. The
/// copy counts only once all of it is there; what was fetched before a
/// failure is taken up where it stopped the next time.
pub async fn keep(playing: Playing, doc: SetDoc, pieces: Vec<SetPiece>, progress: impl Fn(f32)) -> Result<()> {
    let folder = folder();
    std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    let needs = needs(&pieces);
    let count = needs.len().max(1) as f32;
    let mut files = Vec::with_capacity(needs.len());
    for (n, what) in needs.into_iter().enumerate() {
        let target = folder.join(what.file());
        if let Ok(there) = std::fs::metadata(&target) {
            files.push((what, there.len()));
            continue;
        }
        let url = match &what {
            What::Mix(key) => {
                let render = pieces.iter().find_map(|piece| match &piece.kind {
                    Some(GroupKind::Mix(mix)) if mix.key == *key => Some(mix.stream.clone()),
                    _ => None,
                });
                let status = backend().mix_render_status(key, None).await?;
                if !status.as_ref().is_some_and(|status| status.done) {
                    bail!("the set is not rendered whole yet");
                }
                let stream = status.map(|status| status.stream).or(render).unwrap_or_default();
                format!("{}{stream}", backend().base())
            }
            What::Track(id) => backend().file_url(*id, crate::catalogue::Quality::default()).await?,
        };
        // A render's bytes are its key's; a track's are whichever the
        // provider hands out, so a part of one is not gone on with.
        let resumes = matches!(what, What::Mix(_));
        let bytes = fetch(&url, &target, resumes, |share| progress((n as f32 + share) / count)).await?;
        files.push((what, bytes));
    }
    put(|sets| {
        sets.insert(doc.id, Kept { doc, playing, pieces, files });
    })
}

/// How many times a file is gone on with after its connection drops.
const TRIES: usize = 5;

/// Fetch `url` into `target`, beside it until it is whole. Its size.
async fn fetch(url: &str, target: &Path, resumes: bool, share: impl Fn(f32)) -> Result<u64> {
    let part = target.with_extension("part");
    if !resumes {
        let _ = std::fs::remove_file(&part);
    }
    let mut left = TRIES;
    loop {
        let from = std::fs::metadata(&part).map_or(0, |part| part.len());
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&part).with_context(|| format!("writing {}", part.display()))?;
        let mut at = from;
        let got = backend()
            .download(url, from, |bytes, total| {
                file.write_all(bytes).context("no room to write the copy")?;
                at += bytes.len() as u64;
                share(at as f32 / total.max(1) as f32);
                Ok(())
            })
            .await;
        match got {
            Ok(total) if at == total => {
                file.sync_all()?;
                drop(file);
                std::fs::rename(&part, target)?;
                return Ok(total);
            }
            // More than the whole, or a part of something else.
            Ok(total) if at > total => {
                drop(file);
                std::fs::remove_file(&part)?;
            }
            Ok(_) | Err(_) if left > 1 && resumes => {}
            Ok(total) => bail!("only {at} of {total} bytes came"),
            Err(err) => return Err(err),
        }
        left -= 1;
        if left == 0 {
            bail!("the copy could not be finished");
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// What is held of the queue playing for the next hour or so, so that it
/// goes on with the server gone: each file by its name, with its size and
/// its render when it is one. Beside the copies, but nobody asked for it:
/// let go of as it is played.
static AHEAD: Mutex<BTreeMap<String, (u64, Option<MixRender>)>> = Mutex::new(BTreeMap::new());

fn ahead() -> MutexGuard<'static, BTreeMap<String, (u64, Option<MixRender>)>> {
    AHEAD.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a file held ahead is called: not as a copy's, which go when no set
/// kept needs them.
fn ahead_file(what: &What) -> String {
    format!("ahead-{}", what.file())
}

/// Bytes held ahead.
pub fn ahead_bytes() -> u64 {
    ahead().values().map(|(bytes, _)| bytes).sum()
}

/// Hold `what`, from `url`: a render, with what the server says of it, done,
/// or a track.
pub async fn hold(what: &What, url: &str, render: Option<MixRender>) -> Result<()> {
    let folder = folder();
    std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    let name = ahead_file(what);
    let bytes = fetch(url, &folder.join(&name), render.is_some(), |_| {}).await?;
    ahead().insert(name, (bytes, render));
    Ok(())
}

/// Let go of all that is held ahead but `wanted`, and of what an earlier run
/// of the app left.
pub fn hold_only(wanted: &[What]) {
    let wanted: HashSet<String> = wanted.iter().map(ahead_file).collect();
    ahead().retain(|name, _| wanted.contains(name));
    for entry in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("ahead-") && !wanted.contains(name.trim_end_matches(".part")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The render of `key` as if the server said it, when it is on this device:
/// done, and playing with no server at all.
pub fn render(key: &str) -> Option<MixRender> {
    if let Some((_, render)) = ahead().get(&ahead_file(&What::Mix(key.to_string()))) {
        return render.clone();
    }
    let held = kept();
    let (_, sets) = held.as_ref()?;
    let mix = sets.values().flat_map(|set| &set.pieces).find_map(|piece| match &piece.kind {
        Some(GroupKind::Mix(mix)) if mix.key == key => Some(mix),
        _ => None,
    })?;
    Some(MixRender {
        key: mix.key.clone(),
        stream: mix.stream.clone(),
        seconds: mix.seconds,
        rendered: mix.seconds,
        done: true,
        failed: None,
        tracks: mix.cues.clone(),
    })
}

/// Where the player reads `what` from this device, when it is kept or held.
pub fn url(what: &What) -> Option<String> {
    let is_ahead = ahead().contains_key(&ahead_file(what));
    let (path, name) = {
        let held = kept();
        let (folder, sets) = held.as_ref()?;
        let name = if sets.values().any(|set| set.files.iter().any(|(kept, _)| kept == what)) {
            what.file()
        } else if is_ahead {
            ahead_file(what)
        } else {
            return None;
        };
        (folder.join(&name), name)
    };
    // Gone behind the app's back: from the server, as with no copy.
    path.exists().then_some(())?;
    let (port, secret) = listener()?;
    Some(format!("http://127.0.0.1:{port}/{secret}/{name}"))
}

/// Whether `url` is one of `url`'s, read from this device.
pub fn is_here(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") && listener().is_some_and(|(_, secret)| url.contains(&secret))
}

/// The listener's port and the first part of every path it answers, started
/// the first time something is played from here.
fn listener() -> Option<(u16, String)> {
    static LISTENER: OnceLock<Option<(u16, String)>> = OnceLock::new();
    LISTENER
        .get_or_init(|| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
            let port = listener.local_addr().ok()?.port();
            let secret = secret();
            let ours = secret.clone();
            std::thread::Builder::new()
                .name("offline".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let ours = ours.clone();
                        // One for each: the element holds a connection open
                        // for as long as it plays from it.
                        let _ = std::thread::Builder::new().name("offline-file".into()).spawn(move || {
                            let _ = answer(stream, &ours, &|name| Some(kept().as_ref()?.0.join(name)));
                        });
                    }
                })
                .ok()?;
            Some((port, secret))
        })
        .clone()
}

/// A name no other program or page on this machine can guess: the standard
/// hasher is keyed from the system's randomness, afresh for each.
fn secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..2).map(|_| format!("{:016x}", std::collections::hash_map::RandomState::new().build_hasher().finish())).collect()
}

/// Answer one request for `/<secret>/<file>`, whole or the range asked for. A
/// mix with `?at=` is as if it began at that second, as the server's is.
fn answer(mut stream: TcpStream, secret: &str, place: &dyn Fn(&str) -> Option<PathBuf>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?.take(16 * 1024));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    let mut words = first.split_whitespace();
    let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let (path, at) = match path.split_once("?at=") {
        Some((path, at)) => (path, at.parse::<f64>().ok()),
        None => (path, None),
    };
    let name = path.strip_prefix('/').and_then(|path| path.strip_prefix(secret)).and_then(|path| path.strip_prefix('/')).unwrap_or_default();
    // Only what `What::file` writes: nothing that leads out of the folder.
    let ours = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let file = ours.then(|| place(name)).flatten().and_then(|path| std::fs::File::open(path).ok());
    let Some(mut file) = file.filter(|_| matches!(method, "GET" | "HEAD")) else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let before = at.map_or(0, stelly_core::api::stream_byte_at).min(file.metadata()?.len());
    let total = file.metadata()?.len() - before;
    let mut head = [0u8; 4];
    let kind = match file.read(&mut head)? {
        4 if &head == b"fLaC" => "audio/flac",
        _ => "audio/mpeg",
    };
    let Some((from, to)) = span(range.as_deref(), total) else {
        return write!(stream, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let status = match range {
        Some(_) => format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{total}", to.saturating_sub(1)),
        None => "200 OK".to_string(),
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", to - from)?;
    if method == "GET" {
        file.seek(SeekFrom::Start(before + from))?;
        std::io::copy(&mut file.take(to - from), &mut stream)?;
    }
    Ok(())
}

/// The bytes a `Range` header asks for of `total`, from the first to past the
/// last: all of them with none, none when there are no such bytes. Only the
/// first of several ranges, which an audio element never asks for.
fn span(range: Option<&str>, total: u64) -> Option<(u64, u64)> {
    let Some(range) = range else { return Some((0, total)) };
    let (from, to) = range.strip_prefix("bytes=")?.split(',').next()?.trim().split_once('-')?;
    let (from, to) = match (from.parse::<u64>().ok(), to.parse::<u64>().ok()) {
        (Some(from), to) => (from, to.map_or(total, |to| to.saturating_add(1).min(total))),
        (None, Some(last)) => (total.saturating_sub(last), total),
        (None, None) => return None,
    };
    (from < to).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::RemoteTrack;

    #[test]
    fn a_range_is_read_as_a_player_asks() {
        assert_eq!(span(None, 100), Some((0, 100)));
        assert_eq!(span(Some("bytes=0-"), 100), Some((0, 100)));
        assert_eq!(span(Some("bytes=10-19"), 100), Some((10, 20)));
        assert_eq!(span(Some("bytes=90-400"), 100), Some((90, 100)));
        assert_eq!(span(Some("bytes=-10"), 100), Some((90, 100)));
        assert_eq!(span(Some("bytes=100-"), 100), None);
        assert_eq!(span(Some("bytes=-"), 100), None);
        assert_eq!(span(Some("lines=1-2"), 100), None);
    }

    #[test]
    fn only_kept_files_are_served_and_only_by_their_secret_path() {
        let dir = std::env::temp_dir().join(format!("stelly-offline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mix-abc"), b"0123456789").unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let folder = dir.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = answer(stream, "s3cret", &|name| Some(folder.join(name)));
            }
        });
        let ask = |request: &str| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut said = String::new();
            stream.read_to_string(&mut said).unwrap();
            said
        };
        let whole = ask("GET /s3cret/mix-abc HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(whole.starts_with("HTTP/1.1 200 OK") && whole.ends_with("\r\n\r\n0123456789"), "{whole}");
        let part = ask("GET /s3cret/mix-abc HTTP/1.1\r\nrange: bytes=2-4\r\n\r\n");
        assert!(part.contains("206 Partial Content\r\nContent-Range: bytes 2-4/10") && part.ends_with("\r\n\r\n234"), "{part}");
        std::fs::write(dir.join("mix-long"), [vec![b'a'; 576], vec![b'b'; 576]].concat()).unwrap();
        let later = ask("GET /s3cret/mix-long?at=0.03 HTTP/1.1\r\nrange: bytes=0-1\r\n\r\n");
        assert!(later.contains("Content-Range: bytes 0-1/576") && later.ends_with("\r\n\r\nbb"), "{later}");
        assert!(ask("HEAD /s3cret/mix-abc HTTP/1.1\r\n\r\n").ends_with("\r\n\r\n"));
        for path in ["/wrong/mix-abc", "/s3cret/../index.json", "/s3cret/", "/mix-abc", "/s3cret/none"] {
            assert!(ask(&format!("GET {path} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 404"), "{path}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_missing_what_the_clock_had_passed_is_not_whole() {
        use stelly_core::sets::SetTrack;
        let piece = |ids: &[i64]| SetPiece { tracks: ids.iter().map(|&id| RemoteTrack { id, ..RemoteTrack::default() }).collect(), kind: None };
        let doc = SetDoc { tracks: (1..=5).map(|id| SetTrack { id, ..SetTrack::default() }).collect(), gone: vec![2], ..SetDoc::default() };
        let kept = |pieces: &[&[i64]]| Kept { doc: doc.clone(), playing: Playing::of(&doc), pieces: pieces.iter().map(|ids| piece(ids)).collect(), files: Vec::new() };
        assert!(kept(&[&[1], &[3, 4, 5]]).is_whole(), "a track gone is missed by nobody");
        let part = kept(&[&[3, 4, 5]]);
        assert!(!part.is_whole());
        assert_eq!(part.holds(), (3, 4));
    }

    #[test]
    fn a_set_needs_each_file_once() {
        let track = |id| RemoteTrack { id, ..RemoteTrack::default() };
        let alone = |id| SetPiece { tracks: vec![track(id)], kind: None };
        assert_eq!(needs(&[alone(1), alone(2), alone(1)]), vec![What::Track(1), What::Track(2)]);
        assert_eq!(What::Mix("../../a1".into()).file(), "mix-a1");
    }
}
