//! The pipeline: from a catalogue of track ids to a space you can walk.
//!
//!   crawl        favourites, then similar artists, into `tracks`   (crate::crawl)
//!   analyse      middle 90s of each track -> CLAP + descriptors    (analyse)
//!   build-space  features -> space.bin / space.json                (assemble)
//!   layout       UMAP of the space -> 2D map coordinates           (layout)
//!
//! Every stage is resumable and runs in the server's process, whether a
//! client started it or the command line did. A stage reports through a
//! `Job`, which is also how it learns it has been asked to stop.

pub mod analyse;
pub mod assemble;
pub mod audio;
pub mod demo;
pub mod labels;
pub mod layout;
pub mod models;

pub use stelly_audio::{clap, descriptors};

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use stelly_core::api::Progress;

/// Where a `Job` leaves its progress: the step, and when that step began.
pub type ProgressSlot = Arc<Mutex<Option<(Progress, Instant)>>>;

/// Where a stage's progress goes, and whether it should stop.
#[derive(Clone)]
pub struct Job {
    sink: Arc<dyn Fn(&str) + Send + Sync>,
    cancel: Arc<AtomicBool>,
    /// How far along the current step is, for a status to show as a bar.
    progress: ProgressSlot,
}

impl Job {
    pub fn new(sink: impl Fn(&str) + Send + Sync + 'static, cancel: Arc<AtomicBool>) -> Self {
        Self {
            sink: Arc::new(sink),
            cancel,
            progress: Arc::default(),
        }
    }

    /// Report progress into `slot`, where whoever runs the job can read it.
    pub fn reporting(mut self, slot: ProgressSlot) -> Self {
        self.progress = slot;
        self
    }

    /// Progress to stderr, as the command line wants it. Never cancelled.
    pub fn stderr() -> Self {
        Self::new(|line| eprintln!("{line}"), Arc::new(AtomicBool::new(false)))
    }

    pub fn log(&self, line: impl AsRef<str>) {
        (self.sink)(line.as_ref());
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// `done` of `total` through `step`. The clock restarts when the step
    /// changes, so the time spent is the step's own.
    pub fn advance(&self, step: &str, done: u64, total: u64) {
        let mut slot = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let started = match &*slot {
            Some((current, started)) if current.step == step => *started,
            _ => Instant::now(),
        };
        let progress = Progress {
            step: step.to_string(),
            done,
            total,
            seconds: started.elapsed().as_secs_f64(),
        };
        *slot = Some((progress, started));
    }
}

/// What a status reports from a `Job`'s progress slot.
pub fn progress_of(slot: &ProgressSlot) -> Option<Progress> {
    let slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    slot.as_ref().map(|(progress, started)| Progress {
        seconds: started.elapsed().as_secs_f64(),
        ..progress.clone()
    })
}

/// Threads for a stage's own number crunching: every core but one, so the
/// server's runtime always has one to answer requests on.
pub fn stage_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).max(1)
}

/// Put the calling thread behind the server's own threads: a stage's workers
/// then take what the cores have left over rather than an even share with
/// requests. Nice is per thread on Linux, so this touches nothing else. Best
/// effort, and nothing elsewhere.
pub fn step_back() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain system calls on this thread's own id; a refusal leaves
    // the thread as it was.
    unsafe {
        let tid = libc::gettid() as libc::id_t;
        // From wherever the server itself was started, which may already be
        // niced.
        let nice = libc::getpriority(libc::PRIO_PROCESS, tid);
        libc::setpriority(libc::PRIO_PROCESS, tid, (nice + STAGE_NICE).min(19));
    }
}

/// How far `step_back` lowers a worker below the server's own threads.
#[cfg(target_os = "linux")]
const STAGE_NICE: libc::c_int = 10;

/// Where everything lives on this machine.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Where `.env` is read from, and where `login` writes the token.
    pub env_dir: PathBuf,
    /// The corpus: the database, the space, the device tokens. The only thing
    /// here worth a backup.
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    /// Model weights, shared across corpora, so they do not follow the data
    /// directory unless told to.
    pub model_dir: PathBuf,
    /// Fetched excerpts. Disposable.
    pub cache_dir: PathBuf,
    /// Rendered mixes. Disposable too, but beside the excerpts rather than
    /// among them: their cache evicts every MP3 under it.
    pub mix_dir: PathBuf,
    /// DJ exports being written and fetched: whole tracks, held for an hour
    /// at most. Apart from both of the above, whose caches would delete
    /// them.
    pub export_dir: PathBuf,
}

impl Paths {
    /// `STELLY_DATA_DIR`, `STELLY_MODEL_DIR`, `STELLY_CACHE_DIR`,
    /// `STELLY_MIX_DIR`, `STELLY_EXPORT_DIR` and `STELLY_ENV_DIR`, each
    /// falling back to a place in the checkout; the mixes and the exports, to
    /// `mixes` and `exports` beside the excerpts.
    pub fn from_env() -> Self {
        let repo_root = crate::provider::repo_root();
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let data_dir = var("STELLY_DATA_DIR").unwrap_or_else(|| repo_root.join("data"));
        let cache_dir = var("STELLY_CACHE_DIR").unwrap_or_else(|| repo_root.join("cache").join("audio"));
        Self {
            db_path: data_dir.join("stelly.db"),
            model_dir: var("STELLY_MODEL_DIR")
                .unwrap_or_else(|| repo_root.join("data").join("models")),
            mix_dir: var("STELLY_MIX_DIR").unwrap_or_else(|| cache_dir.with_file_name("mixes")),
            export_dir: var("STELLY_EXPORT_DIR").unwrap_or_else(|| cache_dir.with_file_name("exports")),
            cache_dir,
            env_dir: var("STELLY_ENV_DIR").unwrap_or_else(|| repo_root.clone()),
            data_dir,
        }
    }

    /// Everything under one directory, for the demo corpus and tests. Models
    /// stay shared: nobody wants 600MB of weights per scratch directory.
    pub fn under(root: &std::path::Path) -> Self {
        let shared = Self::from_env();
        let data_dir = root.join("data");
        Self {
            db_path: data_dir.join("stelly.db"),
            cache_dir: root.join("cache"),
            mix_dir: root.join("mixes"),
            export_dir: root.join("exports"),
            data_dir,
            model_dir: shared.model_dir,
            env_dir: shared.env_dir,
        }
    }
}
