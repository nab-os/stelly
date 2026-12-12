//! DJ exports: a saved mix written as stelly-mix writes a set for the decks,
//! into a folder the desktop app fetches and puts where it is asked.
//!
//! stelly-mix's `export::write` takes a set, the tracks' analyses and their
//! audio as files, and writes a folder: the tracks in playing order, each
//! copied in and numbered, a playlist, and the target's own files, Rekordbox's
//! XML or Traktor's collection, or the mix points as Serato's cues inside the
//! files. It runs here rather than in the app because everything it needs is
//! here: the analyses are the server's, gigabytes of them, the tracks come
//! from the provider, which only the server speaks to, and stelly-mix is the
//! server's library, which the app does not link.
//!
//! An export is a job, one at a time across the server: each track is
//! fetched whole from the provider, through its bulk lane, in the quality
//! asked for as far as the provider allows, streamed to disk rather than
//! held, then the folder is written, the fetched copies are thrown away, and
//! the folder waits for the app to fetch it a file at a time. What the app
//! has fetched it forgets, and what it never comes back for goes after
//! `KEEP`. Everything is under `Paths::export_dir`, apart from the excerpt
//! cache and the rendered mixes, whose eviction would delete it.
//!
//! The reference mix stelly-mix renders beside a set, and the cue sheet over
//! it, are left out: rendered whole it is the whole set in memory, more than
//! the server has to spare. A saved mix plays again as a stream instead.

use crate::pipeline::audio;
use crate::provider::{Provider, Quality};
use anyhow::{bail, ensure, Context, Result};
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use stelly_core::api::{ExportFile, ExportJob, ExportStage, ExportTarget};
use stelly_mix::api::Way;
use stelly_mix::export::{Options, Target};
use stelly_mix::library::Track;
use stelly_mix::sets::{Planned, Set, Step};
use stelly_mix::source::{Item, Origin, Sources};
use tokio::io::AsyncWriteExt;

/// How long a written folder waits for the app, from the last time it was
/// asked about: the app fetches it as soon as it is ready, so one left this
/// long is one nobody is coming for.
const KEEP: Duration = Duration::from_secs(60 * 60);
/// Exports kept at once, going or waiting to be fetched, each up to a set's
/// worth of whole tracks on disk.
const LIVE: usize = 4;
/// Tries at each track before the export gives up on it.
const FETCH_TRIES: u32 = 3;
/// How long after a failed try the next one waits, times the tries so far.
#[cfg(not(test))]
const RETRY_WAIT: Duration = Duration::from_secs(2);
#[cfg(test)]
const RETRY_WAIT: Duration = Duration::from_millis(10);
/// How long a download may go without a byte before it is given up.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// What the tracks are known by in the set handed to stelly-mix, which
/// names them `source:id`.
const SOURCE: &str = "stelly";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The targets, as the app offers them: stelly-mix's titles and caveats,
/// and what to do with the folder next.
pub fn targets() -> Vec<ExportTarget> {
    Target::ALL
        .into_iter()
        .map(|target| ExportTarget {
            id: target.as_str().to_string(),
            title: target.title().to_string(),
            caveat: target.caveat().map(str::to_string),
            next: next(target).to_string(),
            in_files: matches!(target, Target::Serato | Target::Mixxx),
        })
        .collect()
}

/// What to do with a folder written for `target`, once it is on the disk.
fn next(target: Target) -> &'static str {
    match target {
        Target::Rekordbox => {
            "In Rekordbox, show the rekordbox xml in the tree (Preferences, Advanced, Database, rekordbox xml), point it at the folder's rekordbox.xml, and import the playlist from there: its tracks come with their grid, key and mix points as memory cues."
        }
        Target::Traktor => {
            "In Traktor, import the folder's collection.nml into the collection (right-click Collection in the browser, Import Collection), and the playlist comes with it, its mix points as cues."
        }
        Target::Engine => {
            "In Engine DJ, add the folder to the collection for the playlist, and bring the mix points in through its import of the folder's rekordbox.xml."
        }
        Target::Serato => "In Serato, drag the folder into the library: the mix points are cues inside the files, read as they load.",
        Target::Mixxx => "In Mixxx, import the folder's playlist: the mix points are read from Serato's cues inside the files.",
        Target::Plain => "Open the folder's playlist in any player; the tracks are numbered in the order they play.",
    }
}

/// Where an export's tracks come from: the provider, or a test's files.
pub trait Fetch: Send + Sync + 'static {
    /// Track `id`'s audio written to `stem` with the extension its kind
    /// takes, and the file it went to.
    fn fetch<'a>(&'a self, id: i64, stem: &'a Path) -> BoxFuture<'a, Result<PathBuf>>;
}

/// The provider, through its bulk lane, so an export never holds up anyone
/// browsing.
pub struct ProviderFetch {
    provider: Provider,
    quality: Quality,
    http: reqwest::Client,
}

impl ProviderFetch {
    pub fn new(provider: Provider, quality: Quality) -> Result<Self> {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(READ_TIMEOUT).build()?;
        Ok(Self { provider: provider.bulk(), quality, http })
    }
}

impl Fetch for ProviderFetch {
    fn fetch<'a>(&'a self, id: i64, stem: &'a Path) -> BoxFuture<'a, Result<PathBuf>> {
        Box::pin(async move {
            let file = self.provider.file(id, self.quality).await?;
            ensure!(!file.sample, "the provider only has a preview of track {id}");
            let path = stem.with_extension(audio::extension_of(file.mime_type.as_deref()));
            let response = self.http.get(&file.url).send().await.context("requesting the track")?;
            let response = response.error_for_status().context("requesting the track")?;
            // A piece at a time: a hi-res track is a hundred megabytes and
            // more, which the server has no room to hold.
            let mut out = tokio::fs::File::create(&path).await.with_context(|| format!("making {}", path.display()))?;
            let mut body = response.bytes_stream();
            while let Some(piece) = body.next().await {
                out.write_all(&piece.context("reading the track")?).await?;
            }
            out.flush().await?;
            Ok(path)
        })
    }
}

/// An export as it is asked for: the saved mix, checked against the
/// analyses, which it carries.
pub struct Asked {
    pub user_id: i64,
    pub mix: i64,
    pub name: String,
    pub target: Target,
    /// What makes the same export asked for twice the same one.
    pub quality: Quality,
    pub ids: Vec<i64>,
    pub tracks: Vec<Track>,
    pub ways: Vec<Way>,
}

struct Job {
    user_id: i64,
    quality: Quality,
    report: ExportJob,
    /// Where each of `report.files` is.
    paths: Vec<PathBuf>,
    touched: Instant,
}

impl Job {
    fn going(&self) -> bool {
        matches!(self.report.stage, ExportStage::Waiting | ExportStage::Fetching | ExportStage::Writing)
    }
}

pub struct ExportService {
    root: PathBuf,
    jobs: Arc<Mutex<HashMap<String, Job>>>,
    /// One export at a time: each holds a set's tracks on disk, and the
    /// provider's bulk lane is shared with the analysis.
    gate: Arc<tokio::sync::Semaphore>,
}

impl ExportService {
    /// Exports under `root`, which is emptied: a folder from before a
    /// restart is one nobody can ask for.
    pub fn new(root: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&root);
        Self { root, jobs: Arc::default(), gate: Arc::new(tokio::sync::Semaphore::new(1)) }
    }

    /// Start exporting, or find the same export already going or written.
    pub fn start(&self, asked: Asked, fetch: Arc<dyn Fetch>) -> Result<ExportJob> {
        self.sweep();
        let mut jobs = lock(&self.jobs);
        let same = jobs.values_mut().find(|job| {
            job.user_id == asked.user_id
                && job.report.mix == asked.mix
                && job.report.target == asked.target.as_str()
                && job.quality == asked.quality
                && job.report.stage != ExportStage::Failed
        });
        if let Some(job) = same {
            job.touched = Instant::now();
            return Ok(job.report.clone());
        }
        ensure!(jobs.len() < LIVE, "the server is exporting {LIVE} mixes already; try again once one is fetched");
        let id = format!("{:032x}", rand::random::<u128>());
        let report = ExportJob {
            id: id.clone(),
            mix: asked.mix,
            target: asked.target.as_str().to_string(),
            total: asked.ids.len(),
            ..Default::default()
        };
        jobs.insert(
            id.clone(),
            Job { user_id: asked.user_id, quality: asked.quality, report: report.clone(), paths: Vec::new(), touched: Instant::now() },
        );
        drop(jobs);

        let (root, jobs, gate) = (self.root.join(&id), self.jobs.clone(), self.gate.clone());
        tokio::spawn(async move {
            let outcome = async {
                let _turn = gate.acquire_owned().await?;
                run(&root, &id, &jobs, asked, fetch.as_ref()).await
            }
            .await;
            let mut held = lock(&jobs);
            match (held.get_mut(&id), outcome) {
                (Some(job), Ok((dir, files))) => {
                    job.report.stage = ExportStage::Ready;
                    job.report.folder = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    job.report.dir = dir.to_string_lossy().into_owned();
                    job.report.files = files.iter().map(|(file, _)| file.clone()).collect();
                    job.paths = files.into_iter().map(|(_, path)| path).collect();
                    job.touched = Instant::now();
                }
                (Some(job), Err(err)) => {
                    job.report.stage = ExportStage::Failed;
                    job.report.error = Some(format!("{err:#}"));
                    job.touched = Instant::now();
                    let _ = std::fs::remove_dir_all(&root);
                }
                // Forgotten while it was going.
                (None, _) => {
                    let _ = std::fs::remove_dir_all(&root);
                }
            }
        });
        Ok(report)
    }

    /// How `user_id`'s export `id` is getting on, if they have it.
    pub fn status(&self, user_id: i64, id: &str) -> Option<ExportJob> {
        self.sweep();
        let mut jobs = lock(&self.jobs);
        let job = jobs.get_mut(id).filter(|job| job.user_id == user_id)?;
        job.touched = Instant::now();
        Some(job.report.clone())
    }

    /// File `n` of `user_id`'s written export `id`.
    pub fn file(&self, user_id: i64, id: &str, n: usize) -> Option<PathBuf> {
        let mut jobs = lock(&self.jobs);
        let job = jobs.get_mut(id).filter(|job| job.user_id == user_id)?;
        job.touched = Instant::now();
        job.paths.get(n).cloned()
    }

    /// Forget `user_id`'s export `id`, and its folder with it: fetched, or
    /// not wanted any more. One still going stops at its next track. Whether
    /// they had it.
    pub fn forget(&self, user_id: i64, id: &str) -> bool {
        let mut jobs = lock(&self.jobs);
        if jobs.get(id).is_none_or(|job| job.user_id != user_id) {
            return false;
        }
        let job = jobs.remove(id).expect("just found");
        if !job.going() {
            let _ = std::fs::remove_dir_all(self.root.join(id));
        }
        true
    }

    /// Drop what has not been asked about for `KEEP`, unless it is going.
    fn sweep(&self) {
        let mut jobs = lock(&self.jobs);
        let stale: Vec<String> =
            jobs.iter().filter(|(_, job)| !job.going() && job.touched.elapsed() > KEEP).map(|(id, _)| id.clone()).collect();
        for id in stale {
            jobs.remove(&id);
            let _ = std::fs::remove_dir_all(self.root.join(&id));
        }
    }
}

/// Change job `id`'s report, if it is still wanted; whether it is.
fn report(jobs: &Mutex<HashMap<String, Job>>, id: &str, change: impl FnOnce(&mut ExportJob)) -> bool {
    let mut jobs = lock(jobs);
    let Some(job) = jobs.get_mut(id) else { return false };
    change(&mut job.report);
    job.touched = Instant::now();
    true
}

/// Fetch the tracks into `root` and write the folder beside them: the
/// folder, and each of its files with where it is.
async fn run(
    root: &Path,
    id: &str,
    jobs: &Arc<Mutex<HashMap<String, Job>>>,
    asked: Asked,
    fetch: &dyn Fetch,
) -> Result<(PathBuf, Vec<(ExportFile, PathBuf)>)> {
    let fetched = root.join("tracks");
    tokio::fs::create_dir_all(&fetched).await.with_context(|| format!("making {}", fetched.display()))?;
    let total = asked.ids.len();
    if !report(jobs, id, |job| (job.stage, job.done, job.total) = (ExportStage::Fetching, 0, total)) {
        bail!("forgotten");
    }
    let mut files = Vec::with_capacity(total);
    for (k, &track) in asked.ids.iter().enumerate() {
        let stem = fetched.join(format!("{k:03}"));
        let mut tries = 1;
        let file = loop {
            match fetch.fetch(track, &stem).await {
                Ok(file) => break file,
                Err(err) if tries >= FETCH_TRIES => return Err(err.context(format!("fetching track {track}"))),
                Err(_) => {
                    tokio::time::sleep(RETRY_WAIT * tries).await;
                    tries += 1;
                }
            }
        };
        files.push(file);
        if !report(jobs, id, |job| job.done = k + 1) {
            bail!("forgotten");
        }
    }
    if !report(jobs, id, |job| (job.stage, job.done) = (ExportStage::Writing, 0)) {
        bail!("forgotten");
    }

    let into = root.join("folder");
    let (jobs, id) = (jobs.clone(), id.to_string());
    let written = tokio::task::spawn_blocking(move || {
        write_folder(&asked, &files, &into, &|done| {
            report(&jobs, &id, |job| job.done = done);
        })
    })
    .await??;
    // The copies in the folder are what is handed over.
    let _ = tokio::fs::remove_dir_all(&fetched).await;
    Ok(written)
}

/// The folder for `asked`, written under `into` by stelly-mix, its tracks'
/// audio in `files`, in order; `written` hears how many tracks are in.
/// The folder, and each of its files with where it is.
pub fn write_folder(asked: &Asked, files: &[PathBuf], into: &Path, written: &dyn Fn(usize)) -> Result<(PathBuf, Vec<(ExportFile, PathBuf)>)> {
    ensure!(asked.tracks.len() == asked.ids.len() && files.len() == asked.ids.len(), "a track, an analysis and a file each");
    // The library stelly-mix reads the set against: each analysis, its
    // audio the file fetched for it, and named by its id, as the set names
    // it. The same track twice is two entries alike, and the set finds the
    // first for both.
    let library: Vec<Track> = asked
        .ids
        .iter()
        .zip(&asked.tracks)
        .zip(files)
        .map(|((&id, track), file)| {
            let (artist, title) = track
                .origin
                .as_ref()
                .map(|origin| (origin.item.artist.clone(), origin.item.title.clone()))
                .unwrap_or_else(|| (String::new(), format!("track {id}")));
            let item = Item { id: id.to_string(), artist, title, seconds: Some(track.analysis.seconds) };
            Track { path: file.clone(), origin: Some(Origin { source: SOURCE.into(), item }), ..track.clone() }
        })
        .collect();
    let set = Set {
        id: "export".into(),
        name: asked.name.clone(),
        version: stelly_mix::sets::VERSION,
        created: 0,
        modified: 0,
        tracks: asked.ids.iter().map(|id| format!("{SOURCE}:{id}")).collect(),
        steps: asked
            .ways
            .iter()
            .map(|way| Step {
                out: way.out,
                into: way.into,
                score: way.score,
                sound: way.sound,
                ratio: way.ratio,
                key_steps: way.key_steps,
                energy: way.energy,
                drop_lands: way.drop_lands,
                cuts_drop: way.cuts_drop,
            })
            .collect(),
        seconds: 0.0,
        mean_score: 0.0,
        planned: Planned::default(),
    };
    let options = Options { target: asked.target, tracks: true, reference: false };
    let copied = std::sync::atomic::AtomicUsize::new(0);
    // Every track's audio is its own file, so no source is ever asked.
    let exported = stelly_mix::export::write(&set, &library, &Sources::new(Vec::new()), into, &options, &|said: &str| {
        if said.starts_with("copying ") {
            written(copied.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        }
    })?;
    let files = exported
        .files
        .iter()
        .map(|path| {
            let name = path.strip_prefix(&exported.dir).unwrap_or(path).to_string_lossy().into_owned();
            let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            (ExportFile { name, bytes }, path.clone())
        })
        .collect();
    Ok((exported.dir, files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{track, way};

    /// A FLAC with nothing in it but its STREAMINFO: enough to be tagged,
    /// as stelly-mix's own test of Serato's cues has it.
    fn flac() -> Vec<u8> {
        let mut flac = Vec::from(*b"fLaC");
        flac.extend_from_slice(&[
            0x80, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00,
            0x00, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        flac
    }

    /// Tracks as the provider would hand them over, from memory, counting
    /// what it was asked for.
    struct Files(Mutex<Vec<i64>>);

    impl Fetch for Files {
        fn fetch<'a>(&'a self, id: i64, stem: &'a Path) -> BoxFuture<'a, Result<PathBuf>> {
            Box::pin(async move {
                lock(&self.0).push(id);
                let path = stem.with_extension("flac");
                tokio::fs::write(&path, flac()).await?;
                Ok(path)
            })
        }
    }

    fn asked(target: Target) -> Asked {
        let ids = vec![21, 22, 23];
        let mut tracks: Vec<Track> = [128.0, 130.0, 126.0].iter().map(|&bpm| track(bpm, 80.0)).collect();
        for (k, track) in tracks.iter_mut().enumerate() {
            let item = Item { id: ids[k].to_string(), artist: "Lune".into(), title: format!("Song {k}"), seconds: Some(80.0) };
            track.origin = Some(Origin { source: "qobuz".into(), item });
        }
        let ways = vec![way(&tracks, &ids, 0, 2, 0), way(&tracks, &ids, 1, 2, 0)];
        Asked { user_id: 1, mix: 5, name: "Mix from Lune".into(), target, quality: Quality::Lossless, ids, tracks, ways }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stelly-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(files: &[(ExportFile, PathBuf)]) -> Vec<String> {
        files.iter().map(|(file, _)| file.name.clone()).collect()
    }

    #[test]
    fn each_target_writes_its_own_files() {
        let tracks = ["01 - Lune - Song 0.flac", "02 - Lune - Song 1.flac", "03 - Lune - Song 2.flac", "Mix from Lune.m3u8"];
        for target in Target::ALL {
            let dir = scratch(target.as_str());
            let asked = asked(target);
            let files: Vec<PathBuf> = (0..3)
                .map(|k| {
                    let path = dir.join(format!("{k}.flac"));
                    std::fs::write(&path, flac()).unwrap();
                    path
                })
                .collect();
            let copied = Mutex::new(Vec::new());
            let (folder, written) = write_folder(&asked, &files, &dir.join("out"), &|n| lock(&copied).push(n)).unwrap();
            assert_eq!(folder.file_name().unwrap(), "Mix from Lune");
            assert_eq!(*lock(&copied), [1, 2, 3], "{target}: each track heard of as it is copied");

            let mut expected: Vec<String> = tracks.iter().map(|name| name.to_string()).collect();
            match target {
                Target::Rekordbox | Target::Engine => expected.push("rekordbox.xml".into()),
                Target::Traktor => expected.push("collection.nml".into()),
                Target::Serato | Target::Mixxx | Target::Plain => {}
            }
            assert_eq!(names(&written), expected, "{target}");
            for (file, path) in &written {
                assert_eq!(path.parent(), Some(folder.as_path()), "{target}: {} is in the folder", file.name);
                assert_eq!(file.bytes, std::fs::metadata(path).unwrap().len());
            }

            // Every target's tracks carry the mix points as Serato's cues,
            // which a FLAC keeps in its comments.
            let first = std::fs::read(&written[0].1).unwrap();
            assert!(first.windows(17).any(|w| w == b"SERATO_MARKERS_V2"), "{target}: the cues are in the file");

            let playlist = std::fs::read_to_string(&written[3].1).unwrap();
            assert!(playlist.contains("\n01 - Lune - Song 0.flac\n"), "{target}: the playlist names its tracks by their names alone");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The paths in Rekordbox's XML and Traktor's collection are spelled as
    /// `stelly_core::export` spells them, which is what lets the app move
    /// them to where the folder lands.
    #[test]
    fn the_library_files_move_with_the_folder() {
        for (target, file) in [(Target::Rekordbox, "rekordbox.xml"), (Target::Traktor, "collection.nml")] {
            let dir = scratch(file);
            let files: Vec<PathBuf> = (0..3)
                .map(|k| {
                    let path = dir.join(format!("{k}.flac"));
                    std::fs::write(&path, flac()).unwrap();
                    path
                })
                .collect();
            let (folder, written) = write_folder(&asked(target), &files, &dir.join("out"), &|_| {}).unwrap();
            let text = std::fs::read_to_string(&written.iter().find(|(f, _)| f.name == file).unwrap().1).unwrap();
            let from = folder.to_string_lossy();
            let landed = Path::new("/home/sam/Music/Mix from Lune");
            let moved = stelly_core::export::relocate(file, &text, &from, landed).unwrap();
            assert!(!moved.contains(&*from), "{file} still names the server's folder:\n{moved}");
            let at = match target {
                Target::Rekordbox => "file://localhost/home/sam/Music/Mix%20from%20Lune/03%20-%20Lune%20-%20Song%202.flac".to_string(),
                _ => "KEY=\"/:home/:sam/:Music/:Mix from Lune/:03 - Lune - Song 2.flac\"".to_string(),
            };
            assert!(moved.contains(&at), "{file}:\n{moved}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    async fn ready(service: &ExportService, id: &str) -> ExportJob {
        for _ in 0..200 {
            let job = service.status(1, id).unwrap();
            if !matches!(job.stage, ExportStage::Waiting | ExportStage::Fetching | ExportStage::Writing) {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the export never finished");
    }

    #[tokio::test]
    async fn an_export_is_fetched_written_and_forgotten() {
        let root = scratch("service");
        let service = ExportService::new(root.clone());
        let fetch = Arc::new(Files(Mutex::new(Vec::new())));
        let started = service.start(asked(Target::Rekordbox), fetch.clone()).unwrap();
        assert_eq!((started.mix, started.target.as_str(), started.total), (5, "rekordbox", 3));
        assert_eq!(service.start(asked(Target::Rekordbox), fetch.clone()).unwrap().id, started.id, "the same export asked for again");
        assert!(service.status(2, &started.id).is_none(), "nobody sees anyone else's");

        let job = ready(&service, &started.id).await;
        assert_eq!(job.stage, ExportStage::Ready, "{:?}", job.error);
        assert_eq!(*lock(&fetch.0), [21, 22, 23]);
        assert_eq!(job.folder, "Mix from Lune");
        assert_eq!(job.files.len(), 5);
        assert!(!root.join(&started.id).join("tracks").exists(), "the fetched copies are thrown away");
        let xml = service.file(1, &started.id, 4).unwrap();
        assert!(xml.ends_with("Mix from Lune/rekordbox.xml"));
        assert!(Path::new(&job.dir).join("rekordbox.xml") == xml);
        assert!(service.file(2, &started.id, 4).is_none());
        assert!(service.file(1, &started.id, 5).is_none());

        assert!(!service.forget(2, &started.id));
        assert!(service.forget(1, &started.id));
        assert!(!root.join(&started.id).exists(), "forgotten with its folder");
        assert!(service.status(1, &started.id).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    struct Broken;

    impl Fetch for Broken {
        fn fetch<'a>(&'a self, id: i64, _: &'a Path) -> BoxFuture<'a, Result<PathBuf>> {
            Box::pin(async move { bail!("track {id} is not there") })
        }
    }

    #[tokio::test]
    async fn a_track_that_cannot_be_fetched_fails_the_export_and_says_which() {
        let root = scratch("broken");
        let service = ExportService::new(root.clone());
        let started = service.start(asked(Target::Plain), Arc::new(Broken)).unwrap();
        let job = ready(&service, &started.id).await;
        assert_eq!(job.stage, ExportStage::Failed);
        assert!(job.error.unwrap().contains("fetching track 21"));
        assert!(!root.join(&started.id).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_target_is_offered_with_what_comes_next() {
        let targets = targets();
        assert_eq!(targets.len(), 6);
        for target in &targets {
            assert!(target.id.parse::<Target>().is_ok());
            assert!(!target.next.is_empty());
        }
        assert!(targets.iter().any(|t| t.id == "mixxx" && t.in_files && t.caveat.is_some()));
    }
}
