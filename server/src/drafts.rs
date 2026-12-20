//! The sets being drafted: one job per set at a time, per account. A draft
//! runs on the blocking pool from the set as it was at one revision, and
//! keeps itself only if the set is still there: a newer draft, any edit to
//! the set, or asking stops it, and one that finishes on a set that moved
//! meanwhile is discarded, never merged.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use stelly_core::sets::SetDoc;

use crate::draft::Drafted;
use crate::mixes::Saved;

/// Where a set's draft is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    /// Drafted and saved: `doc` is the set as kept.
    Done,
    /// Stopped by a newer edit or draft, or by asking, or the set moved on.
    Cancelled,
    Failed,
}

/// A draft as `GET /api/sets/{id}/draft` says it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub state: State,
    /// 0..1.
    pub progress: f32,
    /// The set as drafted and saved, once it is done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<SetDoc>,
    /// What the draft could not follow, such as a vibe the server can't hear.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

struct Job {
    id: u64,
    state: State,
    /// The `f32` progress as bits, so the worker thread can write it unlocked.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    doc: Option<SetDoc>,
    said: Option<String>,
}

/// Every account's drafts, the last one asked for of each set.
#[derive(Default)]
pub struct Drafts {
    jobs: Mutex<HashMap<(i64, i64), Job>>,
    next: AtomicU64,
    /// What every draft measured of its bands' sounds, for the next.
    pub scales: crate::draft::BandScales,
}

impl Drafts {
    /// Start drafting `user`'s set `set`, stopping the draft running for it.
    /// `work` plans the draft, checking the flag it is given and reporting
    /// how far it is; `save` keeps what it made and says whether the set was
    /// still where the draft started; `said` is what the draft could not
    /// follow, told with its status. Returns at once, with the job's number.
    pub fn start<W, S, F>(self: &Arc<Self>, user: i64, set: i64, said: Option<String>, work: W, save: S) -> u64
    where
        W: FnOnce(&AtomicBool, &dyn Fn(f32)) -> Result<SetDoc, Drafted> + Send + 'static,
        S: FnOnce(SetDoc) -> F + Send + 'static,
        F: Future<Output = anyhow::Result<Saved>> + Send + 'static,
    {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (progress, cancel) = (Arc::new(AtomicU32::new(0f32.to_bits())), Arc::new(AtomicBool::new(false)));
        let job = Job { id, state: State::Running, progress: progress.clone(), cancel: cancel.clone(), doc: None, said };
        if let Some(older) = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert((user, set), job) {
            older.cancel.store(true, Ordering::Relaxed);
        }
        let drafts = self.clone();
        let cancelled = cancel.clone();
        tokio::spawn(async move {
            let ran = tokio::task::spawn_blocking(move || {
                work(&cancel, &|done| progress.store(done.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed))
            })
            .await;
            let (state, doc) = match ran {
                // Stopped as it finished: what it made is not kept.
                Ok(Ok(_)) if cancelled.load(Ordering::Relaxed) => (State::Cancelled, None),
                Ok(Ok(doc)) => match save(doc).await {
                    Ok(Saved::Done(saved)) => (State::Done, Some(saved)),
                    Ok(Saved::Stale(_)) => (State::Cancelled, None),
                    Err(err) => {
                        eprintln!("saving the draft of set {set}: {err:#}");
                        (State::Failed, None)
                    }
                },
                Ok(Err(Drafted::Cancelled)) => (State::Cancelled, None),
                Ok(Err(Drafted::Failed(why))) => {
                    eprintln!("drafting set {set}: {why}");
                    drafts.say(user, set, id, why);
                    (State::Failed, None)
                }
                Err(err) => {
                    eprintln!("drafting set {set}: {err}");
                    (State::Failed, None)
                }
            };
            drafts.finish(user, set, id, state, doc);
        });
        id
    }

    /// What job `id` could not follow, or why it failed, told with its
    /// status from now: known only once it has read what it works from.
    pub fn say(&self, user: i64, set: i64, id: u64, said: String) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get_mut(&(user, set)).filter(|job| job.id == id) {
            job.said = Some(said);
        }
    }

    /// Job `id` is over, unless it was stopped or replaced meanwhile.
    fn finish(&self, user: i64, set: i64, id: u64, state: State, doc: Option<SetDoc>) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get_mut(&(user, set)).filter(|job| job.id == id && job.state == State::Running) {
            job.state = state;
            job.doc = doc;
            if state == State::Done {
                job.progress.store(1f32.to_bits(), Ordering::Relaxed);
            }
        }
    }

    /// How the set's last draft is getting on, `None` if none was started
    /// since the server did.
    pub fn status(&self, user: i64, set: i64) -> Option<Status> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let job = jobs.get(&(user, set))?;
        Some(Status {
            state: job.state,
            progress: f32::from_bits(job.progress.load(Ordering::Relaxed)),
            doc: job.doc.clone(),
            said: job.said.clone(),
        })
    }

    /// Stop the draft running for the set, if one does.
    pub fn cancel(&self, user: i64, set: i64) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get_mut(&(user, set)).filter(|job| job.state == State::Running) {
            job.cancel.store(true, Ordering::Relaxed);
            job.state = State::Cancelled;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use stelly_core::api::VIBE_UNAVAILABLE;

    fn doc(revision: u64) -> SetDoc {
        SetDoc { id: 5, name: "Friday".into(), revision, ..SetDoc::default() }
    }

    async fn saves(doc: SetDoc) -> anyhow::Result<Saved> {
        Ok(Saved::Done(SetDoc { revision: doc.revision + 1, ..doc }))
    }

    async fn moved(doc: SetDoc) -> anyhow::Result<Saved> {
        Ok(Saved::Stale(SetDoc { revision: doc.revision + 3, ..doc }))
    }

    /// The status once the draft is no longer running.
    async fn settled(drafts: &Drafts, set: i64) -> Status {
        for _ in 0..500 {
            let status = drafts.status(1, set).unwrap();
            if status.state != State::Running {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still running");
    }

    /// Work that runs until it is cancelled, telling `seen` when it is.
    fn until_cancelled(seen: std::sync::mpsc::Sender<()>) -> impl FnOnce(&AtomicBool, &dyn Fn(f32)) -> Result<SetDoc, Drafted> + Send {
        move |cancel, _| {
            while !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            seen.send(()).ok();
            Err(Drafted::Cancelled)
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_runs_and_saves_the_set() {
        let drafts = Arc::new(Drafts::default());
        assert_eq!(drafts.status(1, 5), None);
        let (halfway, go) = (std::sync::mpsc::channel::<()>(), std::sync::mpsc::channel::<()>());
        drafts.start(
            1,
            5,
            None,
            move |_, progress| {
                progress(0.5);
                halfway.0.send(()).unwrap();
                go.1.recv().unwrap();
                Ok(doc(2))
            },
            saves,
        );
        halfway.1.recv().unwrap();
        let running = drafts.status(1, 5).unwrap();
        assert_eq!((running.state, running.progress, running.doc), (State::Running, 0.5, None));
        go.0.send(()).unwrap();
        let done = settled(&drafts, 5).await;
        assert_eq!((done.state, done.progress), (State::Done, 1.0));
        assert_eq!(done.doc.unwrap().revision, 3, "the set as saved");
        assert_eq!(drafts.status(2, 5), None, "another account's set");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_cancels_a_running_draft() {
        let drafts = Arc::new(Drafts::default());
        let (seen, worker) = std::sync::mpsc::channel();
        drafts.start(1, 5, None, until_cancelled(seen), saves);
        assert_eq!(drafts.status(1, 5).unwrap().state, State::Running);
        drafts.cancel(1, 5);
        assert_eq!(drafts.status(1, 5).unwrap().state, State::Cancelled);
        worker.recv_timeout(Duration::from_secs(5)).expect("the work was told to stop");
        assert_eq!(settled(&drafts, 5).await.state, State::Cancelled);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_cancelled_as_it_finishes_is_not_saved() {
        let drafts = Arc::new(Drafts::default());
        let (asked, go) = (std::sync::mpsc::channel::<()>(), std::sync::mpsc::channel::<()>());
        let saved = Arc::new(AtomicBool::new(false));
        let saving = saved.clone();
        drafts.start(
            1,
            5,
            None,
            move |_, _| {
                asked.0.send(()).unwrap();
                go.1.recv().unwrap();
                // Done before it looked at the flag again.
                Ok(doc(2))
            },
            move |doc| {
                saving.store(true, Ordering::Relaxed);
                saves(doc)
            },
        );
        asked.1.recv().unwrap();
        drafts.cancel(1, 5);
        go.0.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(drafts.status(1, 5).unwrap().state, State::Cancelled);
        assert!(!saved.load(Ordering::Relaxed), "a cancelled draft is never saved");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_draft_replaces_the_first() {
        let drafts = Arc::new(Drafts::default());
        let (seen, first) = std::sync::mpsc::channel();
        drafts.start(1, 5, None, until_cancelled(seen), saves);
        drafts.start(1, 5, None, |_, _| Ok(doc(7)), saves);
        first.recv_timeout(Duration::from_secs(5)).expect("the first was told to stop");
        let done = settled(&drafts, 5).await;
        assert_eq!((done.state, done.doc.unwrap().revision), (State::Done, 8));
        // The first finishing late does not take the second's place.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(drafts.status(1, 5).unwrap().state, State::Done);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_on_a_moved_set_is_discarded() {
        let drafts = Arc::new(Drafts::default());
        drafts.start(1, 5, None, |_, _| Ok(doc(2)), moved);
        let status = settled(&drafts, 5).await;
        assert_eq!((status.state, status.doc), (State::Cancelled, None));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_says_what_it_could_not_follow() {
        let drafts = Arc::new(Drafts::default());
        drafts.start(1, 5, Some(VIBE_UNAVAILABLE.to_string()), |_, _| Ok(doc(2)), saves);
        let done = settled(&drafts, 5).await;
        assert_eq!((done.state, done.said.as_deref()), (State::Done, Some("vibe not available on this server")));
        assert_eq!(serde_json::to_value(&done).unwrap()["said"], "vibe not available on this server");
        drafts.start(1, 6, None, |_, _| Ok(doc(2)), saves);
        assert!(serde_json::to_value(settled(&drafts, 6).await).unwrap().get("said").is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_that_cannot_read_its_inputs_fails_and_says_why() {
        // The inputs are read in the job, so the ask is answered at once; a
        // read that fails ends the job as failed, saying what failed.
        let drafts = Arc::new(Drafts::default());
        drafts.start(1, 7, None, |_, _| Err(crate::draft::Drafted::Failed("reading the mix library: gone".into())), saves);
        let done = settled(&drafts, 7).await;
        assert_eq!((done.state, done.said.as_deref()), (State::Failed, Some("reading the mix library: gone")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_draft_that_panics_has_failed() {
        let drafts = Arc::new(Drafts::default());
        drafts.start(1, 5, None, |_, _| panic!("no"), saves);
        assert_eq!(settled(&drafts, 5).await.state, State::Failed);
    }
}
