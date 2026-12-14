//! Sets rendered ahead, so they are ready by the gig. One keeper renders
//! the sets one at a time, the soonest first: those with a day by their day
//! and start, in the slot's own time, then those without one, the one opened
//! last first. A set is rendered run by run, one plan for each run between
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

use stelly_core::sets::{render_runs, SetDoc};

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

/// How much of each set the keeper has rendered, 0..1, for the sets it has
/// asked a render of.
static PROGRESS: Mutex<Option<HashMap<i64, f32>>> = Mutex::new(None);

/// How much of set `id` is rendered, none while nothing has been asked.
pub fn progress(id: i64) -> Option<f32> {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&id).copied()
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
    /// Why it stopped, if it failed.
    pub failed: Option<String>,
}

struct Live(AppState);

impl Renders for Live {
    async fn key(&self, request: &RenderRequest) -> Result<String, String> {
        let mix = self.0.hub.mix().mix().await.map_err(|err| format!("{err:#}"))?;
        let request = request.clone();
        tokio::task::spawn_blocking(move || crate::render::Plan::of(&mix, &request).map(|plan| plan.key().to_string()))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("{err:#}"))
    }

    async fn ask(&self, request: &RenderRequest) -> Result<Asked, String> {
        crate::routes::render_plan(&self.0, request.clone(), None)
            .await
            .map(|render| Asked { done: render.done, failed: render.failed })
            .map_err(|err| err.message().to_string())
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
    tokio::spawn(async move {
        let renders = Live(state.clone());
        let mut keeper = Keeper::default();
        loop {
            let busy = match sets_of(&state).await {
                Ok(sets) => {
                    let busy = keeper.tick(&renders, &sets, crate::likes::now()).await;
                    keeper.publish();
                    busy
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
    let auth = state.auth.clone();
    let users = tokio::task::spawn_blocking(move || auth.users()).await??;
    let mut found = Vec::new();
    for user in users {
        for summary in state.hub.sets(user.id).await? {
            if let Some(doc) = state.hub.set(user.id, summary.id).await?.filter(|doc| doc.opened_at > 0) {
                found.push(doc);
            }
        }
    }
    Ok(found)
}

/// One run of a set: what is asked of the render, and where it stands.
struct Run {
    request: Option<RenderRequest>,
    /// Found when the renderer can say, which it cannot while the library
    /// loads.
    key: Option<String>,
    done: bool,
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

/// The pieces of a set as requests; one that does not read as one is none.
fn requests(doc: &SetDoc) -> Vec<Option<RenderRequest>> {
    render_runs(doc)
        .into_iter()
        .map(|plan| serde_json::from_value(serde_json::to_value(plan).ok()?).ok())
        .collect()
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn days_of(date: &str) -> Option<i64> {
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some(era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468)
}

/// When a set with a day starts, unix seconds, in its slot's own offset.
fn starts_at(doc: &SetDoc) -> Option<i64> {
    let slot = doc.slot.as_ref()?;
    Some(days_of(slot.date.as_deref()?)? * 86_400 + i64::from(slot.start) * 60 - i64::from(slot.utc_offset) * 60)
}

/// Whether nobody will play the set soon: it was dated over a week ago, or
/// has no day and has not been opened for a week.
fn is_stale(doc: &SetDoc, now: i64) -> bool {
    match starts_at(doc) {
        Some(start) => start < now - STALE_AFTER,
        None => doc.opened_at < now - STALE_AFTER,
    }
}

/// The sets in the order they are rendered: those with a day by their start,
/// then the others, the one opened last first.
fn soonest(sets: &[SetDoc]) -> Vec<&SetDoc> {
    let mut order: Vec<&SetDoc> = sets.iter().collect();
    order.sort_by_key(|doc| match starts_at(doc) {
        Some(start) => (0, start, doc.id),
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
}

impl Keeper {
    /// Look at `sets` as they are at `now`: forget those gone, start over
    /// with those whose runs changed, and ask for the render of the next run
    /// of the first set not rendered yet. Whether a render is going on.
    pub(crate) async fn tick<R: Renders>(&mut self, renders: &R, sets: &[SetDoc], now: i64) -> bool {
        self.kept.retain(|id, _| sets.iter().any(|doc| doc.id == *id));
        for doc in sets {
            let plans = requests(doc);
            let signature = format!("{:?}", plans);
            if self.kept.get(&doc.id).is_some_and(|kept| kept.signature == signature) {
                continue;
            }
            let runs = plans.into_iter().map(|request| Run { request, key: None, done: false, retry_at: 0, delay: RETRY_FIRST }).collect();
            self.kept.insert(doc.id, Kept { signature, runs, asked: false });
        }
        // Keys not found yet are looked for again, and what was rendered is
        // looked at still being there.
        for kept in self.kept.values_mut() {
            for run in &mut kept.runs {
                if run.key.is_none() {
                    if let Some(request) = &run.request {
                        run.key = renders.key(request).await.ok();
                    }
                }
                if run.done && !run.key.as_deref().is_some_and(|key| renders.ready(key)) {
                    run.done = false;
                }
            }
        }

        let order = soonest(sets);
        let keys = |wanted: &dyn Fn(&SetDoc) -> bool| -> HashSet<String> {
            order
                .iter()
                .filter(|doc| wanted(doc))
                .filter_map(|doc| self.kept.get(&doc.id))
                .flat_map(|kept| kept.runs.iter().filter_map(|run| run.key.clone()))
                .collect()
        };
        renders.ranks(keys(&|doc| is_stale(doc, now)), keys(&|doc| is_upcoming(doc, now)));

        for doc in order.into_iter().filter(|doc| !is_stale(doc, now)) {
            let Some(kept) = self.kept.get_mut(&doc.id) else { continue };
            for run in kept.runs.iter_mut().filter(|run| !run.done && run.retry_at <= now) {
                let Some(request) = &run.request else { continue };
                kept.asked = true;
                match renders.ask(request).await {
                    Ok(Asked { done: true, .. }) => run.done = true,
                    Ok(Asked { failed: Some(why), .. }) => {
                        eprintln!("set {} is not rendered ahead: {why}", doc.id);
                        run.retry_at = now + run.delay;
                        run.delay = (run.delay * 2).min(RETRY_LAST);
                    }
                    Ok(_) => return true,
                    // Not the render's own failure: the library may not be
                    // loaded yet; asked again at the next look.
                    Err(err) => eprintln!("set {} is not asked to render yet: {err}", doc.id),
                }
            }
        }
        false
    }

    /// How much of set `id` is rendered, none while nothing has been asked.
    pub(crate) fn progress(&self, id: i64) -> Option<f32> {
        let kept = self.kept.get(&id).filter(|kept| kept.asked)?;
        let done = kept.runs.iter().filter(|run| run.done).count();
        Some(done as f32 / kept.runs.len().max(1) as f32)
    }

    /// What `progress` says for every set, where the set list reads it.
    fn publish(&self) {
        let all = self.kept.keys().filter_map(|&id| Some((id, self.progress(id)?))).collect();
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
            Ok(Asked {
                done: self.done.lock().unwrap().contains(&key),
                failed: self.failing.lock().unwrap().contains(&key).then(|| "no".to_string()),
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
                ways: tracks[1..].iter().map(|&to| MixWay { to, ..Default::default() }).collect(),
                ..Default::default()
            },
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
        assert_eq!(keeper.progress(2), Some(1.0 / 3.0));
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

    #[test]
    fn a_cut_is_a_piece_of_its_own() {
        let mut doc = set(2, &[20, 21, 22], Some(soon()), 5);
        doc.plan.ways.retain(|way| way.to != 22);
        assert_eq!(requests(&doc).len(), 2);
    }
}
