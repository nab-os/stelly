//! Sets rendered ahead, so they are ready by the gig. One keeper renders
//! the sets one at a time, the soonest first: those still to come by their
//! day and start, in the slot's own time, then those without one, the one
//! opened last first; a set whose slot is over is not rendered. A set is rendered run by run, one plan for each run between
//! two seams or cuts (`render_runs`), as *Start set* loads them, so what is rendered is what streams.
//!
//! The keeper looks at the sets when the server starts and every minute
//! after (every few seconds while a render is going), and renders a set
//! again when its runs are no longer the ones it last asked for; the render
//! takes over from the old one what agrees with it. Sets nobody will play
//! soon are not rendered, and what is left of theirs is evicted first.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use stelly_core::api::{MixPlan, MixRender, SetRun};
use stelly_core::sets::{is_rendered, last_plays_for, plays_at, render_runs, rows_in_runs, starts, Music, SetDoc};

use crate::render::RenderRequest;
use crate::AppState;

/// A set dated this long ago, or undated and not opened for this long, is
/// not played soon any more.
const STALE_AFTER: i64 = 7 * 86_400;
/// How often the sets are looked at, and how often while a render goes on.
const IDLE_EVERY: Duration = Duration::from_secs(60);
const BUSY_EVERY: Duration = Duration::from_secs(5);
/// How long after a render failed it is tried again, doubling each time it
/// fails again up to the longest.
const RETRY_FIRST: i64 = 10 * 60;
const RETRY_LAST: i64 = 2 * 3600;

/// How much of each set the keeper has rendered, for the sets it has
/// asked a render of, as it saw them.
static PROGRESS: Mutex<Option<HashMap<i64, Readiness>>> = Mutex::new(None);

/// What the keeper saw of a set: its pieces, as `signature` writes them,
/// how much of it is ready, 0..1, and why a piece can't be rendered.
type Readiness = (String, f32, Vec<String>);

/// What the keeper knows of each run of a set, for `/renders`: its key, and
/// why it can't be rendered.
static SEEN: Mutex<Option<HashMap<i64, Published>>> = Mutex::new(None);

/// The runs the keeper saw of a set, each with its request as `piece`
/// writes it.
type Published = Vec<(String, Seen)>;

/// What the keeper knows of one run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Seen {
    pub key: Option<String>,
    pub failed: Option<String>,
}

/// One piece of a set: what is asked of the render, and what else it comes
/// out by.
struct Piece {
    request: Option<RenderRequest>,
    /// Plays as a plain row, and is not rendered, see `sets::is_rendered`.
    plain: bool,
    /// Where the music of the tracks at its ends starts and ends, which the
    /// render leaves the silence outside of out.
    music: Vec<Music>,
}

/// The pieces of a set as the keeper tells one version from another.
fn signature(doc: &SetDoc) -> String {
    written(&pieces(doc))
}

fn written(pieces: &[Piece]) -> String {
    pieces.iter().map(piece).collect()
}

/// One piece of a set as the keeper tells one version of it from another.
fn piece(piece: &Piece) -> String {
    format!("{:?} {} {:?}\n", piece.request, piece.plain, piece.music)
}

/// How much of `doc` is ready to play at `now`, 0..1, and why a piece of it
/// can't be rendered, when one can't: see `readiness_of`.
pub fn readiness(doc: &SetDoc, now: i64) -> (Option<f32>, Vec<String>) {
    let published = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
    readiness_of(published.as_ref().and_then(|all| all.get(&doc.id)), doc, now)
}

/// How much of `doc` is ready, from what the keeper last saw of it: only
/// what it saw of the set as it is now. Nothing for a set with no tracks,
/// nor for one not rendered ahead (never opened as a set, its slot over,
/// or nobody to play it soon) that the keeper never asked a render of; 0
/// for one waiting for its turn, or changed since the keeper looked.
fn readiness_of(seen: Option<&Readiness>, doc: &SetDoc, now: i64) -> (Option<f32>, Vec<String>) {
    if doc.tracks.is_empty() {
        return (None, Vec::new());
    }
    if let Some((_, done, why)) = seen.filter(|(was, ..)| *was == signature(doc)) {
        return (Some(*done), why.clone());
    }
    let ahead = doc.opened_at > 0 && !is_stale(doc, now) && !has_ended(doc, now);
    (ahead.then_some(0.0), Vec::new())
}

/// What the keeper knows of each run of `doc`, run by run: what it saw of
/// a run asked for as it is now, at the same place or another, so an edit
/// elsewhere in the set leaves it its key; nothing known of a run it has
/// not seen as it is.
fn seen_of(published: Option<&Published>, doc: &SetDoc) -> Vec<Seen> {
    let published = published.map(Vec::as_slice).unwrap_or_default();
    pieces(doc)
        .iter()
        .enumerate()
        .map(|(index, asked)| {
            let piece = piece(asked);
            let found = published.get(index).filter(|(was, _)| *was == piece).or_else(|| published.iter().find(|(was, _)| *was == piece));
            found.map(|(_, seen)| seen.clone()).unwrap_or_default()
        })
        .collect()
}

/// What the keeper knows of each run of `doc`, as the set is now.
pub(crate) fn seen_runs(doc: &SetDoc) -> Vec<Seen> {
    let published = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen_of(published.as_ref().and_then(|all| all.get(&doc.id)), doc)
}

/// The runs of `doc`, where each plays in the set, and the render of each
/// that has one: `status` says where a render stands, by its key. A run that
/// is not rendered plays as it is, with no key, render or failure. A render that
/// plays for no time is none.
pub(crate) fn runs_of(doc: &SetDoc, seen: &[Seen], status: impl Fn(&str) -> Option<MixRender>) -> Vec<SetRun> {
    let all = starts(doc);
    let spans = spans(doc);
    let runs = rows_in_runs(doc);
    debug_assert_eq!(spans.len(), runs.len());
    debug_assert_eq!(all.len(), doc.tracks.len());
    runs.into_iter()
        .enumerate()
        .map(|(i, (first, plan))| {
            let rows = first..first + plan.tracks.len();
            let from = all[rows.start];
            let seen = seen.get(i).cloned().unwrap_or_default();
            let plain = !is_rendered(doc, &plan);
            let key = seen.key.filter(|_| !plain);
            SetRun {
                tracks: plan.tracks,
                starts: all[rows].to_vec(),
                from,
                to: from + spans[i],
                render: key.as_deref().and_then(&status).filter(|render| render.seconds > 0.0),
                key,
                failed: seen.failed.filter(|_| !plain),
            }
        })
        .collect()
}

/// What the keeper needs of the renderer.
pub(crate) trait Renders {
    /// What the render of `request` is called, without rendering it.
    async fn key(&self, request: &RenderRequest) -> Result<String, String>;
    /// Render `request`, or find it going or done.
    async fn ask(&self, request: &RenderRequest) -> Result<Asked, String>;
    /// Whether the render of `key` is still there, whole.
    fn ready(&self, key: &str) -> bool;
    /// The keys of the renders to evict first, and those to evict last.
    fn ranks(&self, stale: HashSet<String>, upcoming: HashSet<String>);
}

/// Where a render asked for stands.
pub(crate) struct Asked {
    pub done: bool,
    /// Why it stopped, if it failed, or why it can't be rendered at all.
    pub failed: Option<String>,
    /// Seconds of it rendered from the top, and of it in all.
    pub rendered: f64,
    pub seconds: f64,
}

struct Live(AppState);

impl Renders for Live {
    async fn key(&self, request: &RenderRequest) -> Result<String, String> {
        let mix = self.0.hub.mix().mix().await.map_err(|err| format!("{err:#}"))?;
        let music = self.0.hub.music_at_ends(&mix, &request.tracks).await.map_err(|err| format!("{err:#}"))?;
        let request = request.clone();
        tokio::task::spawn_blocking(move || crate::render::Plan::of(&mix, &request, &music).map(|plan| plan.key().to_string()))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("{err:#}"))
    }

    async fn ask(&self, request: &RenderRequest) -> Result<Asked, String> {
        match crate::routes::render_ahead(&self.0, request.clone()).await {
            Ok(render) => Ok(Asked { done: render.done, failed: render.failed, rendered: render.rendered, seconds: render.seconds }),
            // The plan itself is refused, a track not analysed or analysed
            // again since: the render's own failure, tried again later.
            Err(err) if err.status == axum::http::StatusCode::UNPROCESSABLE_ENTITY => {
                Ok(Asked { done: false, failed: Some(err.message().to_string()), rendered: 0.0, seconds: 0.0 })
            }
            Err(err) => Err(err.message().to_string()),
        }
    }

    fn ready(&self, key: &str) -> bool {
        self.0.hub.render().status(key, None).is_some_and(|render| render.done)
    }

    fn ranks(&self, stale: HashSet<String>, upcoming: HashSet<String>) {
        self.0.hub.render().set_ranks(stale, upcoming);
    }
}

/// Keep the sets rendered, for as long as the server runs.
pub fn start(state: AppState) {
    tokio::spawn(measure_cuts(state.clone()));
    tokio::spawn(async move {
        let renders = Live(state.clone());
        let mut keeper = Keeper::default();
        loop {
            let busy = match unmeasured(&state).await {
                Ok((sets, unmeasured)) => {
                    keeper.unmeasured = unmeasured.into_iter().map(|(id, _)| id).collect();
                    let busy = keeper.tick(&renders, &sets, crate::likes::now()).await;
                    keeper.publish();
                    busy || !keeper.unmeasured.is_empty()
                }
                Err(err) => {
                    eprintln!("the sets to render ahead are not read: {err:#}");
                    false
                }
            };
            tokio::time::sleep(if busy { BUSY_EVERY } else { IDLE_EVERY }).await;
        }
    });
}

/// Every user's sets that have been opened as one: an old saved mix, which
/// never was, is not rendered ahead.
async fn sets_of(state: &AppState) -> anyhow::Result<Vec<SetDoc>> {
    Ok(sets_by_user(state).await?.into_iter().map(|(_, doc)| doc).collect())
}

/// `sets_of`, and those to come with tracks at their cuts still to be
/// measured, the soonest first, each with these.
async fn unmeasured(state: &AppState) -> anyhow::Result<(Vec<SetDoc>, Vec<(i64, Vec<i64>)>)> {
    let sets = sets_of(state).await?;
    let now = crate::likes::now();
    let mut found = Vec::new();
    for doc in soonest(&sets, now).into_iter().filter(|doc| is_to_come(doc, now)) {
        let tracks = state.hub.unmeasured_cuts(doc).await?;
        if !tracks.is_empty() {
            found.push((doc.id, tracks));
        }
    }
    Ok((sets, found))
}

/// Measure where the music at the cuts of the sets to come starts and ends, a
/// set at a time: only those tracks, once each, see `peaks::to_measure`. Apart
/// from the renders, which go on meanwhile.
async fn measure_cuts(state: AppState) {
    loop {
        match unmeasured(&state).await {
            Ok((_, sets)) if !sets.is_empty() => {
                state.hub.measure_music(&sets[0].1).await;
                continue;
            }
            Ok(_) => {}
            Err(err) => eprintln!("the cuts to measure are not read: {err:#}"),
        }
        tokio::time::sleep(IDLE_EVERY).await;
    }
}

/// `sets_of`, each with whose it is.
pub(crate) async fn sets_by_user(state: &AppState) -> anyhow::Result<Vec<(i64, SetDoc)>> {
    let auth = state.auth.clone();
    let users = tokio::task::spawn_blocking(move || auth.users()).await??;
    let mut found = Vec::new();
    for user in users {
        for summary in state.hub.sets(user.id).await? {
            if let Some(doc) = state.hub.set(user.id, summary.id).await?.filter(|doc| doc.opened_at > 0) {
                found.push((user.id, doc));
            }
        }
    }
    Ok(found)
}

/// One run of a set: what is asked of the render, and where it stands.
struct Run {
    piece: Piece,
    /// Found when the renderer can say, which it cannot while the library
    /// loads.
    key: Option<String>,
    done: bool,
    /// How much of it is rendered from the top, 0..1.
    rendered: f64,
    /// Seconds of the set it plays for.
    span: f64,
    /// Why it isn't rendered, when it failed.
    failed: Option<String>,
    /// Not asked again before this unix second, after the render failed.
    retry_at: i64,
    /// How long the next failure holds it off, seconds.
    delay: i64,
}

/// What the keeper has of one set: the runs it last saw, and whether it has
/// asked a render of any.
struct Kept {
    signature: String,
    runs: Vec<Run>,
    asked: bool,
}

/// The pieces of a set; the request of one that does not read as one is none.
fn pieces(doc: &SetDoc) -> Vec<Piece> {
    let request = |plan: &MixPlan| serde_json::from_value(serde_json::to_value(plan).ok()?).ok();
    render_runs(doc)
        .into_iter()
        .map(|plan| {
            let ends = [plan.tracks.first(), plan.tracks.last()];
            Piece {
                request: request(&plan),
                plain: !is_rendered(doc, &plan),
                music: doc.music.iter().filter(|music| ends.contains(&Some(&music.track))).copied().collect(),
            }
        })
        .collect()
}

/// Seconds of the set each of its pieces plays for, by the set's clock,
/// as `pieces` gives them.
fn spans(doc: &SetDoc) -> Vec<f64> {
    let starts = plays_at(doc);
    let Some(&last) = starts.last() else { return Vec::new() };
    let ends_gone = doc.tracks.last().is_some_and(|row| doc.gone.contains(&row.id));
    let end = if ends_gone { last } else { last + last_plays_for(doc) };
    rows_in_runs(doc).iter().map(|(first, run)| starts.get(first + run.tracks.len()).copied().unwrap_or(end) - starts[*first]).collect()
}

/// When a set with a day starts, unix seconds, in its slot's own offset.
fn starts_at(doc: &SetDoc) -> Option<i64> {
    doc.slot.as_ref()?.starts_at()
}

/// Whether the set's slot is over: one played, whose renders it no longer
/// needs ahead.
fn has_ended(doc: &SetDoc, now: i64) -> bool {
    doc.slot.as_ref().and_then(|slot| slot.ends_at()).is_some_and(|end| end <= now)
}

/// Whether nobody will play the set soon: it was dated over a week ago, or
/// has no day and has not been opened for a week.
fn is_stale(doc: &SetDoc, now: i64) -> bool {
    match starts_at(doc) {
        Some(start) => start < now - STALE_AFTER,
        None => doc.opened_at < now - STALE_AFTER,
    }
}

/// The tracks of `doc` its last renders could not fetch.
pub(crate) fn failed_on(doc: &SetDoc) -> Vec<i64> {
    let named = |seen: &Seen| crate::render::unplayable(seen.failed.as_deref()?).map(|it| it.track);
    seen_runs(doc).iter().filter_map(named).collect()
}

/// Whether the set is still to be played, and soon enough to look after.
pub(crate) fn is_to_come(doc: &SetDoc, now: i64) -> bool {
    doc.opened_at > 0 && !is_stale(doc, now) && !has_ended(doc, now)
}

/// Which runs of `doc` play whatever happens to their tracks: rendered whole.
pub(crate) fn ready_runs(state: &AppState, doc: &SetDoc) -> Vec<bool> {
    seen_runs(doc).iter().map(|seen| seen.key.as_deref().is_some_and(|key| Live(state.clone()).ready(key))).collect()
}

/// The sets in the order they are rendered: those still to come by their
/// start, then those with no day, the one opened last first, then those
/// played, the latest first, which are not rendered.
fn soonest(sets: &[SetDoc], now: i64) -> Vec<&SetDoc> {
    let mut order: Vec<&SetDoc> = sets.iter().collect();
    order.sort_by_key(|doc| match starts_at(doc) {
        Some(start) if !has_ended(doc, now) => (0, start, doc.id),
        Some(start) => (2, -start, doc.id),
        None => (1, -doc.opened_at, doc.id),
    });
    order
}

/// Whether the set is yet to be played or was today: its renders are the last
/// to go.
fn is_upcoming(doc: &SetDoc, now: i64) -> bool {
    starts_at(doc).is_some_and(|start| start > now - 86_400)
}

/// The set renders going on, and what they have come to.
#[derive(Default)]
pub(crate) struct Keeper {
    kept: HashMap<i64, Kept>,
    /// The sets with a silence at a cut still to be measured, which changes
    /// the render: they wait for it.
    unmeasured: HashSet<i64>,
}

impl Keeper {
    /// Look at `sets` as they are at `now`: forget those gone, start over
    /// with those whose runs changed, and ask for the render of the next run
    /// of the first set not rendered yet. Whether a render is going on.
    pub(crate) async fn tick<R: Renders>(&mut self, renders: &R, sets: &[SetDoc], now: i64) -> bool {
        self.kept.retain(|id, _| sets.iter().any(|doc| doc.id == *id));
        for doc in sets {
            let pieces = pieces(doc);
            let signature = written(&pieces);
            if self.kept.get(&doc.id).is_some_and(|kept| kept.signature == signature) {
                continue;
            }
            let runs: Vec<Run> = pieces
                .into_iter()
                .zip(spans(doc))
                .map(|(piece, span)| Run { done: piece.plain, piece, key: None, rendered: 0.0, span, failed: None, retry_at: 0, delay: RETRY_FIRST })
                .collect();
            // A set of plain rows only has nothing to render: it is ready.
            let asked = runs.iter().all(|run: &Run| run.done);
            self.kept.insert(doc.id, Kept { signature, runs, asked });
        }
        // Keys not found yet are looked for again, and what was rendered is
        // looked at still being there.
        for kept in self.kept.values_mut() {
            for run in &mut kept.runs {
                if run.key.is_none() {
                    if let Some(request) = &run.piece.request {
                        run.key = renders.key(request).await.ok();
                    }
                }
                if run.done && !run.piece.plain && !run.key.as_deref().is_some_and(|key| renders.ready(key)) {
                    run.done = false;
                    run.rendered = 0.0;
                }
            }
        }

        let order = soonest(sets, now);
        let keys = |wanted: &dyn Fn(&SetDoc) -> bool| -> HashSet<String> {
            order
                .iter()
                .filter(|doc| wanted(doc))
                .filter_map(|doc| self.kept.get(&doc.id))
                .flat_map(|kept| kept.runs.iter().filter_map(|run| run.key.clone()))
                .collect()
        };
        renders.ranks(keys(&|doc| is_stale(doc, now)), keys(&|doc| is_upcoming(doc, now)));

        for doc in order.into_iter().filter(|doc| !is_stale(doc, now) && !has_ended(doc, now) && !self.unmeasured.contains(&doc.id)) {
            let Some(kept) = self.kept.get_mut(&doc.id) else { continue };
            for run in kept.runs.iter_mut().filter(|run| !run.done && run.retry_at <= now) {
                let Some(request) = &run.piece.request else { continue };
                kept.asked = true;
                match renders.ask(request).await {
                    Ok(Asked { done: true, .. }) => {
                        run.done = true;
                        run.failed = None;
                    }
                    Ok(Asked { failed: Some(why), .. }) => {
                        eprintln!("set {} is not rendered ahead: {why}", doc.id);
                        if crate::render::unplayable(&why).is_some() {
                            crate::gone::wake();
                        }
                        run.failed = Some(why);
                        run.retry_at = now + run.delay;
                        run.delay = (run.delay * 2).min(RETRY_LAST);
                    }
                    Ok(Asked { rendered, seconds, .. }) => {
                        run.rendered = if seconds > 0.0 { (rendered / seconds).clamp(0.0, 1.0) } else { 0.0 };
                        run.failed = None;
                        return true;
                    }
                    // Not the render's own failure: the library may not be
                    // loaded yet; asked again at the next look.
                    Err(err) => eprintln!("set {} is not asked to render yet: {err}", doc.id),
                }
            }
        }
        false
    }

    /// How much of set `id` is ready to play, none while nothing has been
    /// asked: the longest stretch from its start that is rendered, or
    /// plays as plain rows, over the set's length.
    pub(crate) fn progress(&self, id: i64) -> Option<f32> {
        let kept = self.kept.get(&id).filter(|kept| kept.asked)?;
        let total: f64 = kept.runs.iter().map(|run| run.span).sum();
        if total <= 0.0 {
            return Some(if kept.runs.iter().all(|run| run.done) { 1.0 } else { 0.0 });
        }
        let mut ready = 0.0;
        for run in &kept.runs {
            if !run.done {
                ready += run.span * run.rendered;
                break;
            }
            ready += run.span;
        }
        Some((ready / total).clamp(0.0, 1.0) as f32)
    }

    /// Why each piece of set `id` can't be rendered, in run order.
    pub(crate) fn failures(&self, id: i64) -> Vec<String> {
        self.kept.get(&id).map_or_else(Vec::new, |kept| kept.runs.iter().filter_map(|run| run.failed.clone()).collect())
    }

    /// Why the first piece of set `id` that can't be rendered can't, for tests.
    #[cfg(test)]
    pub(crate) fn failure(&self, id: i64) -> Option<String> {
        self.failures(id).into_iter().next()
    }

    /// What the keeper saw of set `id`, once it has asked a render of it.
    fn readiness(&self, id: i64) -> Option<Readiness> {
        Some((self.kept.get(&id)?.signature.clone(), self.progress(id)?, self.failures(id)))
    }

    /// What the keeper saw of each run of set `id`, each with its request
    /// as `piece` writes it.
    pub(crate) fn seen(&self, id: i64) -> Option<Published> {
        let kept = self.kept.get(&id)?;
        Some(kept.runs.iter().map(|run| (piece(&run.piece), Seen { key: run.key.clone(), failed: run.failed.clone() })).collect())
    }

    /// What `readiness` and `seen` say for every set, where the set list and
    /// `/renders` read them.
    fn publish(&self) {
        let seen = self.kept.keys().filter_map(|&id| Some((id, self.seen(id)?))).collect();
        *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(seen);
        let all = self.kept.keys().filter_map(|&id| Some((id, self.readiness(id)?))).collect();
        *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::{MixPlan, MixWay};
    use stelly_core::sets::{SetTrack, Slot};

    /// A renderer that asked requests are kept by, finishing when told.
    #[derive(Default)]
    struct Fake {
        asked: Mutex<Vec<Vec<i64>>>,
        done: Mutex<HashSet<String>>,
        failing: Mutex<HashSet<String>>,
        /// Errors the next `n` asks and keys answer with.
        broken: Mutex<usize>,
        stale: Mutex<HashSet<String>>,
        upcoming: Mutex<HashSet<String>>,
        /// How much of a render going on is rendered, 0..1.
        partly: Mutex<f64>,
    }

    impl Renders for Fake {
        async fn key(&self, request: &RenderRequest) -> Result<String, String> {
            let mut broken = self.broken.lock().unwrap();
            if *broken > 0 {
                *broken -= 1;
                return Err("the library is loading".into());
            }
            Ok(format!("{:?}", request.tracks))
        }
        async fn ask(&self, request: &RenderRequest) -> Result<Asked, String> {
            self.asked.lock().unwrap().push(request.tracks.clone());
            let key = format!("{:?}", request.tracks);
            let done = self.done.lock().unwrap().contains(&key);
            let seconds = 600.0;
            Ok(Asked {
                done,
                failed: self.failing.lock().unwrap().contains(&key).then(|| "no".to_string()),
                rendered: if done { seconds } else { seconds * *self.partly.lock().unwrap() },
                seconds,
            })
        }
        fn ready(&self, key: &str) -> bool {
            self.done.lock().unwrap().contains(key)
        }
        fn ranks(&self, stale: HashSet<String>, upcoming: HashSet<String>) {
            *self.stale.lock().unwrap() = stale;
            *self.upcoming.lock().unwrap() = upcoming;
        }
    }

    impl Fake {
        fn finish(&self, tracks: &[i64]) {
            self.done.lock().unwrap().insert(format!("{tracks:?}"));
        }
        fn last_asked(&self) -> Vec<i64> {
            self.asked.lock().unwrap().last().cloned().unwrap_or_default()
        }
    }

    const NOW: i64 = 1_800_000_000;

    fn set(id: i64, tracks: &[i64], date: Option<&str>, opened_at: i64) -> SetDoc {
        SetDoc {
            id,
            tracks: tracks.iter().map(|&id| SetTrack { id, mine: true, open: false, asked_at: None }).collect(),
            plan: MixPlan {
                tracks: tracks.to_vec(),
                ways: tracks[1..].iter().map(|&to| MixWay { to, out_at: (180.0, 195.0), into_at: (0.0, 15.0), ..Default::default() }).collect(),
                ..Default::default()
            },
            lengths: vec![Some(240.0); tracks.len()],
            slot: date.map(|date| Slot { date: Some(date.into()), start: 22 * 60, end: 2 * 60, utc_offset: 60 }),
            opened_at,
            ..Default::default()
        }
    }

    /// A day not long after `NOW`, 2027-01-15.
    fn soon() -> &'static str {
        "2027-01-16"
    }

    #[tokio::test]
    async fn sets_render_soonest_first_one_at_a_time() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![
            set(1, &[10, 11], None, NOW - 100),
            set(2, &[20, 21], Some("2027-01-18"), NOW - 500),
            set(3, &[30, 31], Some(soon()), NOW - 900),
            set(4, &[40, 41], None, NOW - 50),
        ];
        let mut order = Vec::new();
        for _ in 0..8 {
            let busy = keeper.tick(&renders, &sets, NOW).await;
            let asked = renders.last_asked();
            if busy {
                order.push(asked.clone());
                renders.finish(&asked);
            }
        }
        assert_eq!(order, vec![vec![30, 31], vec![20, 21], vec![40, 41], vec![10, 11]], "dated by day, then undated, the last opened first");
        let everything: HashSet<Vec<i64>> = renders.asked.lock().unwrap().iter().cloned().collect();
        assert_eq!(everything.len(), 4);
        assert_eq!(keeper.progress(1), Some(1.0));
    }

    #[tokio::test]
    async fn a_set_is_rendered_once_its_cuts_are_measured_and_holds_no_other_up() {
        let renders = Fake::default();
        let mut keeper = Keeper { unmeasured: HashSet::from([2]), ..Keeper::default() };
        let sets = vec![set(2, &[20, 21], Some(soon()), 5), set(3, &[30, 31], Some("2027-01-20"), 5)];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![30, 31]);
        keeper.unmeasured.clear();
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![20, 21], "the soonest again");
    }

    #[tokio::test]
    async fn one_set_goes_at_a_time() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![set(2, &[20, 21], Some(soon()), 5), set(3, &[30, 31], Some("2027-01-20"), 5)];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(*renders.asked.lock().unwrap(), vec![vec![20, 21]; 2], "the second waits for the first");
        assert_eq!(keeper.progress(2), Some(0.0));
        assert_eq!(keeper.progress(3), None, "nothing asked of it");
    }

    #[tokio::test]
    async fn an_edited_set_renders_again() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let mut sets = vec![set(2, &[20, 21], Some(soon()), 5)];
        renders.finish(&[20, 21]);
        assert!(!keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(keeper.progress(2), Some(1.0));
        let asks = renders.asked.lock().unwrap().len();
        keeper.tick(&renders, &sets, NOW).await;
        assert_eq!(renders.asked.lock().unwrap().len(), asks, "unchanged, it is not asked again");
        sets[0] = set(2, &[20, 22], Some(soon()), 5);
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![20, 22]);
        assert_eq!(keeper.progress(2), Some(0.0));
    }

    #[tokio::test]
    async fn a_set_with_seams_renders_run_by_run() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let mut doc = set(2, &[20, 21, 22, 23, 24], Some(soon()), 5);
        doc.seams = vec![2, 4];
        renders.finish(&[20, 21]);
        let sets = vec![doc];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![22, 23], "each run is a plan of its own, the ways into its tracks");
        // By the set's clock: the first run is 420 s of 1080, a run's last
        // track played to its end.
        let progress = keeper.progress(2).unwrap();
        assert!((progress - 420.0 / 1080.0).abs() < 1e-4, "{progress}");
    }

    /// Readiness is how far from the start it is ready to play, in
    /// seconds: the render going on counts as far as it has got, a piece
    /// of one track is never rendered and plays as it is, and nothing past
    /// a piece not rendered counts.
    #[tokio::test]
    async fn readiness_is_the_rendered_stretch_from_the_start() {
        let renders = Fake::default();
        *renders.partly.lock().unwrap() = 0.5;
        let mut keeper = Keeper::default();
        let mut doc = set(2, &[20, 21, 22, 23], Some(soon()), 5);
        // [20] alone, then [21, 22, 23].
        doc.seams = vec![1];
        let sets = vec![doc];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(*renders.asked.lock().unwrap(), vec![vec![21, 22, 23]], "the piece of one track is not rendered");
        // 240 s for the first, 367.5 + 240 for the rest, half of it rendered.
        let progress = keeper.progress(2).unwrap();
        assert!((progress - (240.0 + 0.5 * 607.5) / 847.5).abs() < 1e-4, "{progress}");
        renders.finish(&[21, 22, 23]);
        keeper.tick(&renders, &sets, NOW).await;
        assert_eq!(keeper.progress(2), Some(1.0));
    }

    /// A piece the render refuses, a track not analysed, is a failure that
    /// is tried again later and said, not asked every few seconds.
    #[tokio::test]
    async fn a_refused_piece_says_why_and_waits() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![set(2, &[20, 21], Some(soon()), 5)];
        renders.failing.lock().unwrap().insert("[20, 21]".into());
        assert!(!keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(keeper.failures(2).first().map(String::as_str), Some("no"));
        keeper.publish();
        assert_eq!(readiness(&sets[0], NOW).1, vec!["no".to_string()]);
        renders.failing.lock().unwrap().clear();
        renders.finish(&[20, 21]);
        keeper.tick(&renders, &sets, NOW + RETRY_FIRST + 1).await;
        assert_eq!((keeper.failures(2), keeper.progress(2)), (Vec::new(), Some(1.0)));
    }

    #[tokio::test]
    async fn old_sets_are_not_rendered_and_are_told_stale() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let old = NOW - 8 * 86_400;
        let sets = vec![
            set(1, &[10, 11], Some("2020-01-01"), old),
            set(2, &[20, 21], None, old),
            set(3, &[30, 31], None, NOW - 86_400),
        ];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![30, 31]);
        let asked = renders.asked.lock().unwrap().clone();
        assert!(!asked.contains(&vec![10, 11]) && !asked.contains(&vec![20, 21]));
        let stale = renders.stale.lock().unwrap().clone();
        assert_eq!(stale, HashSet::from(["[10, 11]".to_string(), "[20, 21]".to_string()]));
    }

    #[tokio::test]
    async fn a_set_whose_slot_is_over_is_not_rendered() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        // Played last night, 22:00 to 02:00; and one with no day.
        let sets = vec![set(1, &[10, 11], Some("2027-01-14"), NOW), set(2, &[20, 21], None, NOW - 50)];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(*renders.asked.lock().unwrap(), vec![vec![20, 21]], "the played one is passed over");
        renders.finish(&[20, 21]);
        assert!(!keeper.tick(&renders, &sets, NOW).await, "and not asked after");
        let order: Vec<i64> = soonest(&[set(3, &[1], Some("2027-01-10"), 0), set(1, &[1], Some("2027-01-14"), 0), set(2, &[1], None, 0), set(4, &[1], Some("2027-01-20"), 0)], NOW)
            .iter()
            .map(|doc| doc.id)
            .collect();
        assert_eq!(order, vec![4, 2, 1, 3], "to come, no day, then played, the latest first");
    }

    #[tokio::test]
    async fn a_failing_piece_does_not_hold_the_others_up() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![set(2, &[20, 21], Some(soon()), 5), set(3, &[30, 31], Some("2027-01-20"), 5)];
        renders.failing.lock().unwrap().insert("[20, 21]".into());
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert_eq!(renders.last_asked(), vec![30, 31], "the failed one is passed over");
        let asks = renders.asked.lock().unwrap().iter().filter(|a| **a == vec![20, 21]).count();
        keeper.tick(&renders, &sets, NOW + 60).await;
        assert_eq!(renders.asked.lock().unwrap().iter().filter(|a| **a == vec![20, 21]).count(), asks, "not before its time");
        keeper.tick(&renders, &sets, NOW + RETRY_FIRST + 1).await;
        assert_eq!(renders.asked.lock().unwrap().iter().filter(|a| **a == vec![20, 21]).count(), asks + 1, "then again");
    }

    #[tokio::test]
    async fn a_key_that_could_not_be_found_is_looked_for_again() {
        let renders = Fake::default();
        *renders.broken.lock().unwrap() = 1;
        let mut keeper = Keeper::default();
        let sets = vec![set(2, &[20, 21], Some(soon()), 5)];
        assert!(keeper.tick(&renders, &sets, NOW).await);
        assert!(keeper.kept[&2].runs[0].key.is_none());
        keeper.tick(&renders, &sets, NOW + 5).await;
        assert_eq!(keeper.kept[&2].runs[0].key.as_deref(), Some("[20, 21]"));
    }

    #[tokio::test]
    async fn an_evicted_piece_is_ready_no_more_and_renders_again() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![set(2, &[20, 21], Some(soon()), 5)];
        renders.finish(&[20, 21]);
        keeper.tick(&renders, &sets, NOW).await;
        assert_eq!(keeper.progress(2), Some(1.0));
        renders.done.lock().unwrap().clear();
        assert!(keeper.tick(&renders, &sets, NOW + 60).await, "asked again");
        assert_eq!(keeper.progress(2), Some(0.0));
    }

    #[tokio::test]
    async fn upcoming_sets_are_told_apart_from_old_ones() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let sets = vec![set(1, &[10, 11], Some(soon()), 5), set(2, &[20, 21], Some("2027-01-05"), 5)];
        keeper.tick(&renders, &sets, NOW + 86_400).await;
        assert_eq!(*renders.upcoming.lock().unwrap(), HashSet::from(["[10, 11]".to_string()]));
    }

    #[tokio::test]
    async fn every_failing_piece_is_said() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let mut doc = set(2, &[20, 21, 22, 23], Some(soon()), 5);
        doc.seams = vec![2];
        renders.failing.lock().unwrap().extend(["[20, 21]".to_string(), "[22, 23]".to_string()]);
        keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
        assert_eq!(keeper.failures(2), vec!["no".to_string(), "no".to_string()]);
        assert_eq!(keeper.failures(2).first().map(String::as_str), Some("no"));
        assert_eq!(readiness_of(keeper.readiness(2).as_ref(), &doc, NOW).1.len(), 2);
    }

    /// What the set list hears: nothing for a set with no tracks, nothing
    /// that a render of what the set was before covered, and a set the
    /// keeper has not got to yet waiting for its turn.
    #[tokio::test]
    async fn readiness_is_said_only_of_the_set_as_it_is() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let doc = set(2, &[20, 21], Some(soon()), 5);
        renders.finish(&[20, 21]);
        keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
        let seen = keeper.readiness(2);
        assert_eq!(readiness_of(seen.as_ref(), &doc, NOW), (Some(1.0), Vec::new()));
        // Drafted again since: the render of the old one is not its own.
        let drafted = set(2, &[30, 31, 32], Some(soon()), 5);
        assert_eq!(readiness_of(seen.as_ref(), &drafted, NOW), (Some(0.0), Vec::new()), "waiting to render");
        // No tracks, no render to speak of, before or after the keeper looks.
        let empty = SetDoc { tracks: Vec::new(), plan: MixPlan::default(), lengths: Vec::new(), ..drafted.clone() };
        assert_eq!(readiness_of(None, &empty, NOW), (None, Vec::new()));
        let mut keeper = Keeper::default();
        keeper.tick(&renders, std::slice::from_ref(&empty), NOW).await;
        assert_eq!(readiness_of(keeper.readiness(2).as_ref(), &empty, NOW), (None, Vec::new()));
        // Over, or never opened as a set: not rendered ahead, nothing said.
        assert_eq!(readiness_of(None, &drafted, NOW + 30 * 86_400), (None, Vec::new()));
        assert_eq!(readiness_of(None, &set(3, &[40, 41], None, 0), NOW), (None, Vec::new()));
    }

    #[test]
    fn a_cut_is_a_piece_of_its_own() {
        let mut doc = set(2, &[20, 21, 22], Some(soon()), 5);
        doc.plan.ways.retain(|way| way.to != 22);
        assert_eq!(pieces(&doc).len(), 2);
    }

    #[test]
    fn a_sets_runs_say_their_place_key_and_render() {
        // [20, 21] | seam | [22] | cut | [23, 24]
        let mut doc = set(2, &[20, 21, 22, 23, 24], Some(soon()), 5);
        doc.seams = vec![2];
        doc.plan.ways.retain(|way| way.to != 23);
        let seen = vec![Seen { key: Some("a".into()), failed: None }, Seen { key: Some("b".into()), failed: None }, Seen { key: Some("c".into()), failed: None }];
        let render = |key: &str, seconds: f64| MixRender { key: key.into(), stream: format!("/api/mix/render/{key}/stream/s"), seconds, rendered: 100.0, done: false, failed: None, tracks: vec![] };
        let status = |key: &str| (key == "a").then(|| render("a", 400.0));
        let runs = runs_of(&doc, &seen, status);
        assert_eq!(runs.iter().map(|run| run.tracks.clone()).collect::<Vec<_>>(), vec![vec![20, 21], vec![22], vec![23, 24]]);
        assert_eq!(runs.iter().map(|run| (run.from, run.to)).collect::<Vec<_>>(), vec![(0.0, 420.0), (420.0, 660.0), (660.0, 1087.5)]);
        assert_eq!(runs[0].starts, vec![0.0, 187.5]);
        assert_eq!(runs[0].render.as_ref().map(|render| render.stream.as_str()), Some("/api/mix/render/a/stream/s"));
        assert_eq!((runs[1].key.clone(), runs[1].render.clone()), (None, None), "one track plays as it is");
        assert_eq!((runs[2].key.as_deref(), runs[2].render.is_none()), (Some("c"), true), "not rendered, or evicted");
        let refused = runs_of(&doc, &[Seen { key: None, failed: Some("track 21 has no mix analysis".into()) }], |_| None);
        assert_eq!(refused[0].failed.as_deref(), Some("track 21 has no mix analysis"));
        assert!(refused[2].key.is_none(), "unseen: no key");
        assert!(runs_of(&SetDoc::default(), &[], |_| None).is_empty(), "no tracks, no runs");
        let empty = runs_of(&doc, &seen, |key| Some(render(key, 0.0)));
        assert!(empty.iter().all(|run| run.render.is_none()), "a render that plays for no time is none");
        assert_eq!(empty[0].key.as_deref(), Some("a"));
    }

    #[tokio::test]
    async fn the_keeper_says_each_runs_key_for_the_set_as_it_is() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        let mut doc = set(2, &[20, 21, 22, 23], Some(soon()), 5);
        doc.seams = vec![2];
        renders.finish(&[20, 21]);
        renders.failing.lock().unwrap().insert("[22, 23]".into());
        keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
        let published = keeper.seen(2).unwrap();
        let seen: Vec<Seen> = published.iter().map(|(_, seen)| seen.clone()).collect();
        assert_eq!(seen, vec![Seen { key: Some("[20, 21]".into()), failed: None }, Seen { key: Some("[22, 23]".into()), failed: Some("no".into()) }]);
        assert_eq!(seen_of(Some(&published), &doc), seen);
        let edited = set(2, &[20, 21, 24, 23], Some(soon()), 5);
        assert_eq!(seen_of(Some(&published), &edited), vec![Seen::default()], "another version's keys are not its");
        assert_eq!(seen_of(None, &doc), vec![Seen::default(); 2]);
    }

    #[tokio::test]
    async fn an_edit_in_one_run_leaves_the_others_their_keys() {
        let renders = Fake::default();
        let mut keeper = Keeper::default();
        // [20, 21] | seam | [22, 23] | seam | [24, 25]
        let mut doc = set(2, &[20, 21, 22, 23, 24, 25], Some(soon()), 5);
        doc.seams = vec![2, 4];
        keeper.tick(&renders, std::slice::from_ref(&doc), NOW).await;
        let published = keeper.seen(2).unwrap();
        let mut edited = doc.clone();
        edited.plan.ways.iter_mut().find(|way| way.to == 25).unwrap().out_at = (170.0, 190.0);
        assert_ne!(signature(&edited), signature(&doc), "the set is another version");
        let seen = seen_of(Some(&published), &edited);
        assert_eq!(seen[0].key.as_deref(), Some("[20, 21]"), "the run before the edit keeps its key");
        assert_eq!(seen[1].key.as_deref(), Some("[22, 23]"));
        assert_eq!(seen[2], Seen::default(), "the run edited is not known as it is");
        let mut moved = doc.clone();
        moved.seams = vec![4];
        let seen = seen_of(Some(&published), &moved);
        assert_eq!((seen.len(), seen[1].key.as_deref()), (2, Some("[24, 25]")), "a run found at another place");
    }
}
