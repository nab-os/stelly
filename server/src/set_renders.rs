//! Sets rendered ahead, so they are ready by the gig. One keeper renders
//! the sets one at a time, the soonest first: those with a day by their day
//! and start, in the slot's own time, then those without one, the one opened
//! last first. A set is rendered run by run, one plan for each run between
//! two seams, as *Start set* loads them, so what is rendered is what streams.
//!
//! The keeper looks at the sets when the server starts and every minute
//! after (every few seconds while a render is going), and renders a set
//! again when its runs are no longer the ones it last asked for; the render
//! takes over from the old one what agrees with it. Sets nobody will play
//! soon are not rendered, and what is left of theirs is evicted first.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use stelly_core::api::MixPlan;
use stelly_core::sets::SetDoc;

use crate::render::RenderRequest;
use crate::AppState;

/// A set dated this long ago, or undated and not opened for this long, is
/// not played soon any more.
const STALE_AFTER: i64 = 7 * 86_400;
/// How often the sets are looked at, and how often while a render goes on.
const IDLE_EVERY: Duration = Duration::from_secs(60);
const BUSY_EVERY: Duration = Duration::from_secs(5);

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
    /// Render `request`, or find it going or done; whether it is done.
    async fn ask(&self, request: &RenderRequest) -> Result<bool, String>;
    /// The keys of the renders to evict first.
    fn stale(&self, keys: HashSet<String>);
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

    async fn ask(&self, request: &RenderRequest) -> Result<bool, String> {
        crate::routes::render_plan(&self.0, request.clone(), None)
            .await
            .map(|render| render.done)
            .map_err(|err| err.message().to_string())
    }

    fn stale(&self, keys: HashSet<String>) {
        self.0.hub.render().set_stale(keys);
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
    /// `None` for a run that cannot be rendered, a way missing in it.
    request: Option<RenderRequest>,
    key: Option<String>,
    done: bool,
    failed: bool,
}

/// What the keeper has of one set: the runs it last saw, and whether it has
/// asked a render of any.
struct Kept {
    signature: String,
    runs: Vec<Run>,
    asked: bool,
}

/// The runs of a set, a plan each: the rows from one seam to the next, with
/// the ways into them. A run with a way missing is `None`.
fn runs(doc: &SetDoc) -> Vec<Option<MixPlan>> {
    let mut bounds = vec![0];
    bounds.extend(doc.seams.iter().copied().filter(|&seam| seam > 0 && seam < doc.tracks.len()));
    bounds.push(doc.tracks.len());
    bounds
        .windows(2)
        .filter(|run| run[0] < run[1])
        .map(|run| {
            let tracks: Vec<i64> = doc.tracks[run[0]..run[1]].iter().map(|track| track.id).collect();
            let ways = tracks[1..]
                .iter()
                .map(|id| doc.plan.ways.iter().find(|way| way.to == *id).cloned())
                .collect::<Option<Vec<_>>>()?;
            Some(MixPlan { tracks, ways, ..Default::default() })
        })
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
            let plans = runs(doc);
            let signature = serde_json::to_string(&plans).unwrap_or_default();
            if self.kept.get(&doc.id).is_some_and(|kept| kept.signature == signature) {
                continue;
            }
            let mut kept = Vec::new();
            for plan in plans {
                let request = plan.and_then(|plan| serde_json::from_value::<RenderRequest>(serde_json::to_value(plan).ok()?).ok());
                let key = match &request {
                    Some(request) => renders.key(request).await.ok(),
                    None => None,
                };
                let failed = request.is_none() || key.is_none();
                kept.push(Run { request, key, done: false, failed });
            }
            self.kept.insert(doc.id, Kept { signature, runs: kept, asked: false });
        }

        let order = soonest(sets);
        let stale: HashSet<String> = order
            .iter()
            .filter(|doc| is_stale(doc, now))
            .filter_map(|doc| self.kept.get(&doc.id))
            .flat_map(|kept| kept.runs.iter().filter_map(|run| run.key.clone()))
            .collect();
        renders.stale(stale);

        for doc in order.into_iter().filter(|doc| !is_stale(doc, now)) {
            let Some(kept) = self.kept.get_mut(&doc.id) else { continue };
            for run in kept.runs.iter_mut().filter(|run| !run.done && !run.failed) {
                let Some(request) = &run.request else { continue };
                kept.asked = true;
                match renders.ask(request).await {
                    Ok(true) => run.done = true,
                    Ok(false) => return true,
                    Err(err) => {
                        eprintln!("set {} is not rendered ahead: {err}", doc.id);
                        run.failed = true;
                    }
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
    use stelly_core::api::MixWay;
    use stelly_core::sets::{SetTrack, Slot};

    /// A renderer that asked requests are kept by, finishing when told.
    #[derive(Default)]
    struct Fake {
        asked: Mutex<Vec<Vec<i64>>>,
        done: Mutex<HashSet<Vec<i64>>>,
        stale: Mutex<HashSet<String>>,
    }

    impl Renders for Fake {
        async fn key(&self, request: &RenderRequest) -> Result<String, String> {
            Ok(format!("{:?}", request.tracks))
        }
        async fn ask(&self, request: &RenderRequest) -> Result<bool, String> {
            self.asked.lock().unwrap().push(request.tracks.clone());
            Ok(self.done.lock().unwrap().contains(&request.tracks))
        }
        fn stale(&self, keys: HashSet<String>) {
            *self.stale.lock().unwrap() = keys;
        }
    }

    impl Fake {
        fn finish(&self, tracks: &[i64]) {
            self.done.lock().unwrap().insert(tracks.to_vec());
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
}
