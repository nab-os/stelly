//! A saved mix exported for DJ software, from the desktop app: the folder
//! stelly-mix writes for a set, its tracks numbered in playing order, a
//! playlist, and the mix points where the program reads them, Rekordbox's or
//! Engine's XML, Traktor's collection, or Serato's cues inside the files.
//!
//! The server writes the folder, see `server/src/export.rs`: it has the
//! analyses, the provider and stelly-mix. The app asks where to put it, in
//! the system's folder dialog, follows the server while it fetches the
//! tracks and writes, then fetches the folder a file at a time into a folder
//! of the mix's name there, moving the paths in the XML and the collection
//! to where they landed, see `stelly_core::export`, and tells the server it
//! is done with it. Only the desktop app writes a folder; a phone has none to
//! hand a DJ program.

use super::generate::failure;
use super::mixes::Mixes;
use crate::api::{ExportJob, ExportRequest, ExportStage, ExportTarget};
use crate::backend::backend;
use crate::catalogue::Quality;
use anyhow::{bail, Context, Result};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// How often the server is asked how an export is getting on.
const POLL: Duration = Duration::from_secs(1);
/// How much of a file comes in between two redraws of the bar.
const REDRAW_BYTES: u64 = 4 << 20;

/// Whether this build can export: it needs a folder dialog, which only the
/// desktop app has.
pub const AVAILABLE: bool = cfg!(all(feature = "desktop", not(target_os = "android")));

/// Where an export of a saved mix has got.
#[derive(Clone, Debug, PartialEq)]
pub enum Exporting {
    /// Asked for, the server not yet heard from.
    Asking { title: String },
    /// The server fetching the tracks and writing the folder.
    Server { title: String, job: ExportJob },
    /// The folder coming over into `folder`.
    Saving { title: String, folder: PathBuf, bytes: u64, of: u64 },
    Done { title: String, folder: PathBuf, next: String },
    Failed(String),
}

impl Exporting {
    fn going(&self) -> bool {
        !matches!(self, Exporting::Done { .. } | Exporting::Failed(_))
    }
}

/// The exports, kept for the life of the window beside the saved mixes, so
/// one goes on while its page is left.
#[derive(Clone, Copy)]
pub struct DjExports {
    /// What the server can export for, once asked.
    targets: Signal<Option<Result<Vec<ExportTarget>, String>>>,
    /// Each saved mix's last export, by its id.
    going: Signal<HashMap<i64, Exporting>>,
}

impl DjExports {
    pub fn new() -> Self {
        Self { targets: Signal::new(None), going: Signal::new(HashMap::new()) }
    }

    fn set(self, id: i64, state: Exporting) {
        let mut going = self.going;
        going.write().insert(id, state);
    }

    fn targets(self) {
        let mut targets = self.targets;
        spawn_forever(async move {
            let found = backend().export_targets().await.map_err(|err| failure(&err));
            targets.set(Some(found));
        });
    }
}

impl Default for DjExports {
    fn default() -> Self {
        Self::new()
    }
}

/// The folder to put an export in, from the system's dialog; `None` if it
/// was closed without one.
#[cfg(all(feature = "desktop", not(target_os = "android")))]
async fn pick_folder() -> Option<PathBuf> {
    let picked = rfd::AsyncFileDialog::new().set_title("Where to put the mix's folder").pick_folder().await?;
    Some(picked.path().to_path_buf())
}

#[cfg(not(all(feature = "desktop", not(target_os = "android"))))]
async fn pick_folder() -> Option<PathBuf> {
    None
}

/// Export saved mix `id` for `target`, into a folder of its name in one the
/// person picks.
async fn export(exports: DjExports, id: i64, target: ExportTarget, quality: Quality) {
    let Some(parent) = pick_folder().await else { return };
    let title = target.title.clone();
    exports.set(id, Exporting::Asking { title: title.clone() });
    let mut job_id = None;
    let outcome = async {
        let mut job = backend().export_mix(id, &ExportRequest { target: target.id.clone(), quality }).await.map_err(|err| failure(&err))?;
        job_id = Some(job.id.clone());
        loop {
            match job.stage {
                ExportStage::Ready => break,
                ExportStage::Failed => return Err(job.error.unwrap_or_else(|| "the server could not write the folder".into())),
                _ => exports.set(id, Exporting::Server { title: title.clone(), job: job.clone() }),
            }
            tokio::time::sleep(POLL).await;
            job = backend().export_job(&job.id).await.map_err(|err| failure(&err))?;
        }
        let folder = free(&parent.join(&job.folder));
        save(&job, &folder, |bytes, of| exports.set(id, Exporting::Saving { title: title.clone(), folder: folder.clone(), bytes, of }))
            .await
            .map_err(|err| format!("{err:#}"))?;
        Ok(folder)
    }
    .await;
    // The server keeps the folder until it is told, whatever became of it.
    if let Some(job) = job_id {
        let _ = backend().forget_export(&job).await;
    }
    exports.set(
        id,
        match outcome {
            Ok(folder) => Exporting::Done { title, folder, next: target.next },
            Err(message) => Exporting::Failed(message),
        },
    );
}

/// `wanted`, or the first of "name (2)", "name (3)"… not already there: an
/// export never writes over another.
fn free(wanted: &Path) -> PathBuf {
    if !wanted.exists() {
        return wanted.to_path_buf();
    }
    let name = wanted.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    (2..)
        .map(|n| wanted.with_file_name(format!("{name} ({n})")))
        .find(|candidate| !candidate.exists())
        .expect("a free name, sooner or later")
}

/// Whether `name` is a file's name and nothing more, which is all an
/// export's folder has: never a way out of the folder it is saved into.
fn plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None))
}

/// Fetch `job`'s files into `folder`, made for them, each written beside
/// its name and moved there once whole; `progress` hears the bytes so far of
/// them all.
async fn save(job: &ExportJob, folder: &Path, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    let of: u64 = job.files.iter().map(|file| file.bytes).sum();
    let mut bytes = 0;
    progress(0, of);
    for (n, file) in job.files.iter().enumerate() {
        if !plain_name(&file.name) {
            bail!("the server named a file {:?}, which is not a name in a folder", file.name);
        }
        let path = folder.join(&file.name);
        if stelly_core::export::RELOCATED.contains(&file.name.as_str()) {
            // A few kilobytes, which name the tracks by where they are.
            let mut text = Vec::new();
            backend()
                .export_file(&job.id, n, |piece| {
                    text.extend_from_slice(piece);
                    Ok(())
                })
                .await?;
            let text = String::from_utf8(text).with_context(|| format!("{} is not text", file.name))?;
            let moved = stelly_core::export::relocate(&file.name, &text, &job.dir, folder).unwrap_or(text);
            std::fs::write(&path, moved).with_context(|| format!("writing {}", path.display()))?;
            bytes += file.bytes;
            continue;
        }
        let part = folder.join(format!("{}.part", file.name));
        let mut out = std::io::BufWriter::new(std::fs::File::create(&part).with_context(|| format!("making {}", part.display()))?);
        let mut shown = bytes;
        backend()
            .export_file(&job.id, n, |piece| {
                out.write_all(piece).with_context(|| format!("writing {}", part.display()))?;
                bytes += piece.len() as u64;
                if bytes - shown >= REDRAW_BYTES {
                    shown = bytes;
                    progress(bytes, of);
                }
                Ok(())
            })
            .await?;
        out.into_inner().map_err(|err| err.into_error())?.sync_all()?;
        std::fs::rename(&part, &path).with_context(|| format!("naming {}", path.display()))?;
        progress(bytes, of);
    }
    Ok(())
}

/// "12.3 MB": an export's size, as its bar says it.
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// What the server is doing for an export, in a line, and how far it is.
fn server_line(job: &ExportJob) -> (String, Option<f64>) {
    let of = job.total.max(1);
    match job.stage {
        ExportStage::Waiting => ("waiting for another export to finish…".into(), None),
        ExportStage::Fetching => (format!("fetching the tracks, {} of {}", job.done, job.total), Some(job.done as f64 / of as f64)),
        ExportStage::Writing => (format!("writing the folder, {} of {} tracks in", job.done, job.total), Some(job.done as f64 / of as f64)),
        ExportStage::Ready => ("written".into(), Some(1.0)),
        ExportStage::Failed => ("failed".into(), None),
    }
}

/// The qualities a mix's tracks can be fetched in, CD quality first: what
/// DJ software plays everywhere, and a FLAC, which takes Serato's cues.
const QUALITIES: [(Quality, &str); 3] = [(Quality::Lossless, "CD quality"), (Quality::Hires, "Hi-res"), (Quality::Lossy, "Lossy")];

/// "export for…" on a saved mix's page, opened to the programs it can be
/// exported for, then the export's progress and where it went. Nothing in a
/// build with no folder to write to.
#[component]
pub fn DjExport(id: i64) -> Element {
    let mixes = use_context::<Mixes>();
    let exports = mixes.dj;
    let mut open = use_signal(|| false);
    let mut quality = use_signal(|| Quality::Lossless);
    if !AVAILABLE {
        return rsx! {};
    }
    let state = exports.going.read().get(&id).cloned();
    let going = state.as_ref().is_some_and(Exporting::going);
    let targets = exports.targets.read().clone();

    rsx! {
        div { class: "actions",
            button {
                class: if open() { "on" } else { "" },
                "aria-expanded": "{open()}",
                title: "a folder of its tracks in order, with a playlist and the mix points as cues, for Rekordbox, Traktor, Engine, Serato or Mixxx",
                disabled: going,
                onclick: move |_| {
                    if exports.targets.peek().as_ref().is_none_or(|found| found.is_err()) {
                        exports.targets();
                    }
                    open.toggle();
                },
                "Export for DJ software…"
            }
        }
        if open() && !going {
            div { class: "dj-export",
                div { class: "actions",
                    span { class: "muted", "the tracks in" }
                    for (choice, label) in QUALITIES {
                        button {
                            class: if quality() == choice { "chip active" } else { "chip" },
                            onclick: move |_| quality.set(choice),
                            "{label}"
                        }
                    }
                }
                match targets {
                    None => rsx! { p { class: "muted", "loading…" } },
                    Some(Err(message)) => rsx! { p { class: "error", "{message}" } },
                    Some(Ok(targets)) => rsx! {
                        ul { class: "list",
                            for target in targets {
                                li { key: "{target.id}", class: "row dj-export-target",
                                    button {
                                        class: "chip",
                                        title: "choose where its folder goes",
                                        onclick: {
                                            let target = target.clone();
                                            move |_| {
                                                open.set(false);
                                                spawn_forever(export(exports, id, target.clone(), quality()));
                                            }
                                        },
                                        "{target.title}"
                                    }
                                    span { class: "muted",
                                        if target.in_files && quality() == Quality::Lossy {
                                            "Its mix points go into the files only when they are FLAC: choose CD quality or better. "
                                        }
                                        if let Some(caveat) = &target.caveat {
                                            "{caveat}"
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
            }
        }
        match state {
            None => rsx! {},
            Some(Exporting::Asking { title }) => rsx! {
                div { class: "stage-progress",
                    div { class: "bar waiting", div {} }
                    span { class: "muted", "exporting for {title}: asking the server…" }
                }
            },
            Some(Exporting::Server { title, job }) => {
                let (line, fill) = server_line(&job);
                rsx! {
                    div { class: "stage-progress",
                        match fill {
                            Some(fill) => rsx! { div { class: "bar", div { style: "transform: scaleX({fill:.4})" } } },
                            None => rsx! { div { class: "bar waiting", div {} } },
                        }
                        span { class: "muted", "exporting for {title}: {line}" }
                    }
                }
            }
            Some(Exporting::Saving { title, folder, bytes, of }) => {
                let fill = bytes as f64 / of.max(1) as f64;
                rsx! {
                    div { class: "stage-progress",
                        div { class: "bar", div { style: "transform: scaleX({fill:.4})" } }
                        span { class: "muted",
                            "exporting for {title}: saving into {folder.display()}, {megabytes(bytes)} of {megabytes(of)}"
                        }
                    }
                }
            }
            Some(Exporting::Done { title, folder, next }) => rsx! {
                p { class: "muted", "Exported for {title} into {folder.display()}." }
                p { class: "muted", "{next}" }
            },
            Some(Exporting::Failed(message)) => rsx! {
                p { class: "error", "The export failed: {message}" }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_never_writes_over_another() {
        let dir = std::env::temp_dir().join(format!("stelly-dj-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Mix from Lune")).unwrap();
        std::fs::create_dir_all(dir.join("Mix from Lune (2)")).unwrap();
        assert_eq!(free(&dir.join("Mix from Lune")), dir.join("Mix from Lune (3)"));
        assert_eq!(free(&dir.join("Another")), dir.join("Another"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_plain_name_is_written() {
        assert!(plain_name("01 - Lune - A Song.flac"));
        assert!(plain_name("rekordbox.xml"));
        assert!(!plain_name("../escape.flac"));
        assert!(!plain_name("/etc/passwd"));
        assert!(!plain_name("a/b.flac"));
        assert!(!plain_name(""));
    }

    #[test]
    fn the_servers_progress_reads_in_a_line() {
        let job = ExportJob { stage: ExportStage::Fetching, done: 3, total: 12, ..Default::default() };
        assert_eq!(server_line(&job), ("fetching the tracks, 3 of 12".into(), Some(0.25)));
        assert_eq!(server_line(&ExportJob::default()).1, None, "waiting has no bar to fill");
    }
}
