//! Auto: with `Session::auto` on, the server swaps a track still to come
//! that the queue cannot mix into well for one it can, while there is time.
//!
//! One keeper per session, started when a device turns Auto on and ending
//! when one turns it off, as the endless keeper and the mixer are. Every
//! time the session changes it looks at the rows past the lock row, see
//! `Session::lock_row`, that start within `STEER_AHEAD`, earliest first. A
//! row whose way in is risky, see `mixing::level`, that nobody holds, see
//! `Session::is_locked`, and that is not a mix segment's while the queue is
//! not mixed, see `Session::holds_mix`, is replaced by the track that goes
//! best between its neighbours, when that goes at least ok, as an edit of
//! the server's own the listener can undo, see `Playback::edit`. One row
//! per change: the queue changed is looked at again.
//!
//! A cut no swap can fix is left as it is: one the listener picked, out of
//! a track playing whole, of a run full, or for the analysis of a track
//! other than the one coming in. A pair that found nothing, or whose edit
//! was refused, is not asked about again until the queue or the track
//! playing moves. A gap Auto swapped a track into, or a track it put in, is
//! not swapped again until the track playing moves, the mixer maybe
//! cutting into its pick too, and a track it took out is never offered
//! again while it is on. What the mixer says of a gap is taken only from a
//! layout of the queue as it is, see `Session::gap`: after an edit, Auto's
//! own too, its cuts say how the old queue joined until it lays the queue
//! out again. The swap lands only while the row is still unlocked and Auto
//! still on, see `Playback::edit_if`, the listener having maybe played on
//! while the track was being found.
//!
//! While a started set's curve leads, see `Session::curve_energy`, the
//! track is found among those that hold the energy the curve asks for where
//! the row plays, `Recipe::Steer` held there; only when none of them goes
//! between its neighbours is it found among all.

use crate::playback::Playback;
use std::sync::Arc;
use crate::AppState;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::api::{GenerateRequest, Recipe};
use stelly_core::catalogue::RemoteTrack;
use stelly_core::mixing::{level, CutWhy, Level, OK_FROM};
use stelly_core::session::{Gap, Op, Session, Steer, STEER_AHEAD};

/// How far a tempo may move, in percent, as `/api/mix/between` lets it by
/// default.
const STRETCH: f64 = 6.0;

/// How many bridges are weighed: the best that has a row in the space is
/// taken.
const BRIDGES: usize = 10;

/// How many tracks near a set's curve are weighed as bridges.
const NEAR_THE_CURVE: usize = 40;

/// The artist penalty, the app's default, as the other keepers use.
const PENALTY: f32 = 0.10;

/// What Auto needs from the rest of the server, which its tests stand in
/// for.
pub(crate) trait AutoHands: Sync {
    /// The track that goes best between `before` and `after`, or after
    /// `before` when nothing follows, none of `exclude`, with how well, see
    /// `bridges::combined`; none when nothing goes there. With `near`, one
    /// of the tracks that recipe walks to when any of them goes there.
    fn bridge(
        &self,
        before: i64,
        after: Option<i64>,
        exclude: Vec<i64>,
        near: Option<Recipe>,
    ) -> impl Future<Output = Option<(RemoteTrack, f64)>> + Send;
    /// Unix seconds now, the clock a set's curve is read by.
    fn now(&self) -> i64 {
        crate::likes::now()
    }
}

/// The server's own hands, for one listener.
struct Server {
    state: AppState,
    playback: Arc<Playback>,
}

impl AutoHands for Server {
    async fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>, near: Option<Recipe>) -> Option<(RemoteTrack, f64)> {
        if let Some(recipe) = near {
            let request = GenerateRequest {
                recipe,
                count: NEAR_THE_CURVE,
                penalty: PENALTY,
                weights: self.state.hub.tuning(self.playback.acts_for()).await.unwrap_or_default(),
                exclude: exclude.clone(),
                best: false,
            };
            let walked = crate::routes::generate_for(&self.state, self.playback.acts_for(), request).await;
            let only: Vec<i64> = walked.map(|steps| steps.iter().map(|step| step.track.track_id).collect()).unwrap_or_default();
            if !only.is_empty() {
                if let Some(found) = self.bridged(before, after, exclude.clone(), Some(only)).await {
                    return Some(found);
                }
            }
        }
        self.bridged(before, after, exclude, None).await
    }
}

impl Server {
    /// `bridge` among `only`, the best of them, or among all.
    async fn bridged(&self, before: i64, after: Option<i64>, exclude: Vec<i64>, only: Option<Vec<i64>>) -> Option<(RemoteTrack, f64)> {
        let among = only.is_some();
        let service = self.state.hub.mix().clone();
        let mix = service.mix().await.ok()?;
        let refused = self.state.hub.refused(self.playback.acts_for()).await.unwrap_or_default();
        let ask = crate::bridges::Ask {
            from: Some(before),
            to: after,
            stretch: STRETCH,
            tempo: None,
            limit: BRIDGES,
            except: exclude.into_iter().chain(refused).collect(),
            only,
        };
        let found = tokio::task::spawn_blocking(move || {
            let scale = service.scale(&mix);
            crate::bridges::between(&mix, scale, &ask)
        })
        .await
        .ok()?
        .ok()?;
        let mut scored: Vec<(i64, f64)> = found
            .iter()
            .filter(|bridge| bridge.fits(true, after.is_some()))
            .map(|bridge| {
                let score = crate::bridges::combined(bridge.into.as_ref().map(|way| way.score), bridge.out.as_ref().map(|way| way.score));
                (bridge.track_id, score)
            })
            .collect();
        // Those asked for come in the walk's order, not ranked.
        if among {
            scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        let ids: Vec<i64> = scored.iter().map(|(id, _)| *id).collect();
        let rows = crate::routes::on_space(&self.state, move |space| space.tracks(&ids)).await.ok()?;
        let (row, score) = scored.into_iter().find_map(|(id, score)| Some((rows.iter().find(|track| track.track_id == id)?.as_remote(), score)))?;
        Some((crate::routes::with_lengths(&self.state, &self.playback, vec![row]).await.remove(0), score))
    }
}

/// Keep `playback`'s queue on Auto for as long as it is, unless a keeper
/// already does.
pub fn keep(state: AppState, playback: Arc<Playback>) {
    if !playback.claim_auto() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, &Server { state, playback: playback.clone() }).await;
        playback.release_auto();
    });
}

/// The keeper's loop: every time the session changes, fix the earliest
/// risky row it may, until Auto is turned off.
pub(crate) async fn run(playback: &Playback, hands: &impl AutoHands) {
    let mut changes = playback.subscribe();
    // The pairs that found nothing or were refused, as of the queue and row
    // playing they were tried at.
    let mut tried: HashSet<(i64, i64)> = HashSet::new();
    let mut tried_at: Option<(u64, usize)> = None;
    let mut swaps = Swaps::default();
    loop {
        let session = playback.snapshot();
        if !session.auto {
            return;
        }
        let at = (session.queue_version, session.index);
        if tried_at != Some(at) {
            tried.clear();
            tried_at = Some(at);
        }
        swaps.playing(session.index);
        if let Some(row) = risky(&session, &tried, &swaps) {
            let (before, old) = (&session.queue[row - 1], &session.queue[row]);
            let after = session.queue.get(row + 1).map(|track| track.id);
            let mut exclude: Vec<i64> = session.queue.iter().map(|track| track.id).collect();
            exclude.extend(swaps.removed.iter().filter(|id| !exclude.contains(id)).collect::<Vec<_>>());
            // A set's curve where the row plays.
            let starts = session.row_starts(session.position);
            let energy = session.curve_energy(hands.now(), starts.get(row - session.index).copied().unwrap_or(0.0));
            let near = energy.map(|energy| Recipe::Steer { seed: before.id, steer: Steer::Hold, from_energy: Some(energy) });
            let found = hands.bridge(before.id, after, exclude, near).await;
            let landed = match found {
                Some((track, score)) if score >= OK_FROM => {
                    let new = track.id;
                    let op = Op::Place { track, at: row, replace: true };
                    // Still on, the same track playing, and the row not
                    // locked since: played on, it may be Next now.
                    let still = |now: &Session| now.auto && now.index == session.index && !now.is_locked(row, now.position);
                    let landed = playback.edit_if(op, format!("Auto replaced {}", old.title), session.queue_version, still);
                    if landed {
                        swaps.swapped(before.id, after, old.id, new);
                    }
                    landed
                }
                _ => false,
            };
            if !landed {
                tried.insert((before.id, old.id));
            }
            // Looked at again at once: the queue changed, or the next row.
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// What Auto swapped, so that it never swaps a gap back and forth: the
/// mixer may well cut into its pick too.
#[derive(Default)]
struct Swaps {
    /// The row playing the rest is of.
    index: Option<usize>,
    /// The gaps swapped into, by the tracks either side, and the tracks put
    /// in: each left until the track playing moves.
    gaps: HashSet<(i64, Option<i64>)>,
    put_in: HashSet<i64>,
    /// The tracks taken out, never offered again while Auto is on.
    removed: Vec<i64>,
}

impl Swaps {
    /// Forget the gaps swapped once another track plays.
    fn playing(&mut self, index: usize) {
        if self.index != Some(index) {
            self.gaps.clear();
            self.put_in.clear();
            self.index = Some(index);
        }
    }

    fn swapped(&mut self, before: i64, after: Option<i64>, old: i64, new: i64) {
        self.gaps.insert((before, after));
        self.put_in.insert(new);
        if !self.removed.contains(&old) {
            self.removed.push(old);
        }
    }

    /// Whether the row was swapped into already, or holds Auto's pick.
    fn done(&self, session: &Session, row: usize) -> bool {
        let after = session.queue.get(row + 1).map(|track| track.id);
        self.gaps.contains(&(session.queue[row - 1].id, after)) || self.put_in.contains(&session.queue[row].id)
    }
}

/// The earliest row Auto may fix: past the lock row, starting within
/// `STEER_AHEAD`, held by nobody, not swapped into already while this
/// track plays, see `Swaps`, and mixed into riskily, see `risky_gap`, the
/// pair not tried already.
fn risky(session: &Session, tried: &HashSet<(i64, i64)>, swaps: &Swaps) -> Option<usize> {
    let position = session.position;
    for (row, start) in (session.index..session.queue.len()).zip(session.row_starts(position)) {
        if start > STEER_AHEAD {
            break;
        }
        // Past the lock row, held by nobody, and not a mix segment's own
        // while nothing would lay it out again.
        if session.is_locked(row, position) || session.holds_mix(row) {
            continue;
        }
        let (before, track) = (&session.queue[row - 1], &session.queue[row]);
        if tried.contains(&(before.id, track.id)) || swaps.done(session, row) {
            continue;
        }
        if risky_gap(session.gap(row - 1), track.id) {
            return Some(row);
        }
    }
    None
}

/// Whether Auto takes the gap into track `into` for risky, as the mixer
/// says of the queue as it is, see `Session::gap`: a cut a swap could fix,
/// or a way scored risky. A cut the listener picked, out of a track playing
/// whole, of a run full, or for another track's analysis would stand
/// whatever went in. A way the stream does not say goes ok, nothing saying
/// it will go badly; a gap not laid out yet, or played whole, is not known
/// to go badly either.
fn risky_gap(gap: Option<Gap>, into: i64) -> bool {
    match gap {
        Some(Gap::Cut(CutWhy::Picked | CutWhy::Playing | CutWhy::RunFull)) => false,
        Some(Gap::Cut(CutWhy::NotAnalysed(id))) if id != into => false,
        Some(Gap::Cut(why)) => level(None, Some(why)) == Level::Risky,
        Some(Gap::Mixed(way)) => level(way, None) == Level::Risky,
        Some(Gap::Waiting | Gap::Whole) | None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use stelly_core::api::MixWay;
    use stelly_core::session::{Command, MixSegment};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), duration: Some(300), streamable: true, ..Default::default() }
    }

    fn device() -> stelly_core::api::Device {
        stelly_core::api::Device {
            id: 1,
            name: "phone".into(),
            scope: stelly_core::api::Scope::Play,
            created_at: String::new(),
            last_seen: None,
            user_id: 1,
            user: String::new(),
        }
    }

    fn send(playback: &Playback, op: Op) {
        let queue_version = playback.snapshot().queue_version;
        playback.command(&device(), Command { op, queue_version, stamp: None }).unwrap();
    }

    type Meanwhile = Box<dyn FnOnce() + Send>;

    /// What a bridge was asked: the track before, the one after, and what
    /// not to put in.
    type Asked = (i64, Option<i64>, Vec<i64>);

    /// The server's hands as the tests have them: each bridge a new track,
    /// 100 on, scored `score`, or nothing without one; what it was asked
    /// kept, and `meanwhile` done once while the first is asked.
    #[derive(Default)]
    struct Fake {
        score: Option<f64>,
        asked: Mutex<Vec<Asked>>,
        /// What each bridge was asked to be near.
        near: Mutex<Vec<Option<Recipe>>>,
        /// The clock, when the test sets it.
        now: Option<i64>,
        meanwhile: Mutex<Option<Meanwhile>>,
    }

    impl Fake {
        fn scoring(score: f64) -> Self {
            Self { score: Some(score), ..Self::default() }
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl AutoHands for Fake {
        async fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>, near: Option<Recipe>) -> Option<(RemoteTrack, f64)> {
            self.near.lock().unwrap().push(near);
            let n = {
                let mut asked = self.asked.lock().unwrap();
                asked.push((before, after, exclude));
                asked.len() as i64
            };
            if let Some(meanwhile) = self.meanwhile.lock().unwrap().take() {
                meanwhile();
            }
            Some((track(100 + n), self.score?))
        }

        fn now(&self) -> i64 {
            self.now.unwrap_or_else(crate::likes::now)
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    /// Tracks 1 to `n`, 300 seconds each, paused at the start of the first,
    /// mixed, and the mixer saying the tracks of `cut` are cut out of, and
    /// why: rows 0 to 2 are locked by time, rows 3 and 4 start within
    /// `STEER_AHEAD`.
    fn queued(n: i64, cut: &[(i64, CutWhy)]) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: (1..=n).map(track).collect(), index: 0, group: None, what: None, on: false });
        send(&playback, Op::Pause);
        send(&playback, Op::Mixed { on: true });
        cuts(&playback, cut);
        playback
    }

    /// The mixer laying out the queue as it is now, cut out of `cut`.
    fn cuts(playback: &Playback, cut: &[(i64, CutWhy)]) {
        let session = playback.snapshot();
        assert!(playback.mix(session.queue_version, session.index, Vec::new(), cut.to_vec(), Vec::new()));
    }

    async fn auto(playback: &Arc<Playback>, fake: &Arc<Fake>) -> tokio::task::JoinHandle<()> {
        send(playback, Op::Auto { on: true });
        let keeper = {
            let (playback, fake) = (playback.clone(), fake.clone());
            tokio::spawn(async move { run(&playback, &*fake).await })
        };
        settle().await;
        keeper
    }

    /// A mix segment of 4 into 5 by a way of `score`, 300 seconds a track.
    fn segment(score: f64) -> stelly_core::session::GroupKind {
        let cues = [4, 5]
            .iter()
            .enumerate()
            .map(|(k, &track_id)| stelly_core::api::MixCue {
                own: None,
                track_id,
                enters: k as f64 * 300.0,
                leaves: (k + 1) as f64 * 300.0,
                transition: (k == 0).then_some((280.0, 300.0)),
                swap: (k == 0).then_some(290.0),
            })
            .collect();
        let way = stelly_core::api::MixWay { to: 5, score, ..Default::default() };
        stelly_core::session::GroupKind::Mix(stelly_core::session::MixSegment { key: "seg".into(), seconds: 600.0, cues, ways: vec![way], ..Default::default() })
    }

    /// Tracks 1 to 3, a mix segment of 4 into 5 by a way of `score`, then
    /// 6 and 7, paused at the start of the first, the queue not mixed.
    fn with_segment(score: f64) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: (1..=3).map(track).collect(), index: 0, group: None, what: None, on: false });
        send(&playback, Op::Append { tracks: vec![track(4), track(5)], group: Some(segment(score)) });
        send(&playback, Op::Append { tracks: vec![track(6), track(7)], group: None });
        send(&playback, Op::Pause);
        assert!(playback.snapshot().mixed(3).is_some() && playback.snapshot().mixed(4).is_some());
        playback
    }

    fn ids(playback: &Playback) -> Vec<i64> {
        playback.snapshot().queue.iter().map(|track| track.id).collect()
    }

    #[tokio::test]
    async fn auto_replaces_an_unlocked_track_whose_way_in_is_risky() {
        // 3 cuts into 4, row 3: past the lock row, within reach.
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        assert_eq!(playback.snapshot().lock_row(0.0), 2);
        let fake = Arc::new(Fake::scoring(0.4));
        let keeper = auto(&playback, &fake).await;
        assert_eq!(fake.asked(), vec![(3, Some(5), vec![1, 2, 3, 4, 5, 6, 7])]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5, 6, 7]);
        let session = playback.snapshot();
        assert_eq!(session.undo_top.as_deref(), Some("Auto replaced t4"));
        assert!(!session.locked.contains(&101), "the server's, not put in by hand");

        // The mixer has not laid the new queue out yet, the old cut out of
        // 3 still standing: Auto waits for it.
        send(&playback, Op::Seek { position: 1.0 });
        settle().await;
        assert_eq!(fake.asked().len(), 1);

        // Off, it stops.
        send(&playback, Op::Auto { on: false });
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
    }

    #[tokio::test]
    async fn auto_swaps_in_tracks_near_the_curve() {
        use stelly_core::session::{Playing, SetPiece};
        use stelly_core::sets::{Curve, Shape, Slot};
        let curve = Curve::preset(Shape::TwoPeaks);
        // 23:00 on 2026-12-14, UTC, to 02:00.
        let slot_start = 20_801 * 86_400 + 23 * 3600;
        let set = |slot: bool| {
            let playback = Playback::new();
            let playing = Playing {
                id: 3,
                name: "Friday".into(),
                slot: slot.then(|| Slot { date: Some("2026-12-14".into()), start: 23 * 60, end: 2 * 60, utc_offset: 0 }),
                curve: Some(curve.clone()),
                ..Playing::default()
            };
            let pieces = (1..=7).map(|id| SetPiece { tracks: vec![track(id)], kind: None }).collect();
            // Open: 4 and 5.
            send(&playback, Op::StartSet { playing, pieces, at: 0, locked: vec![1, 2, 3, 6, 7] });
            send(&playback, Op::Pause);
            send(&playback, Op::Mixed { on: true });
            cuts(&playback, &[(3, CutWhy::Tempo)]);
            playback
        };
        // Row 3 plays 900 seconds on: at 00:30, half way through the slot.
        let now = slot_start + 5400 - 900;
        let playback = set(true);
        let fake = Arc::new(Fake { now: Some(now), ..Fake::scoring(0.6) });
        let _keeper = auto(&playback, &fake).await;
        let near = Recipe::Steer { seed: 3, steer: Steer::Hold, from_energy: Some(curve.at(0.5)) };
        assert_eq!(fake.near.lock().unwrap().clone(), vec![Some(near)]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5, 6, 7]);

        // A lit steer leads instead: Auto bridges as it always has.
        let playback = set(true);
        send(&playback, Op::Steer { steer: Some(Steer::Calmer) });
        let fake = Arc::new(Fake { now: Some(now), ..Fake::scoring(0.6) });
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.near.lock().unwrap().first(), Some(&None));

        // No slot, no curve to follow.
        let playback = set(false);
        let fake = Arc::new(Fake { now: Some(now), ..Fake::scoring(0.6) });
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.near.lock().unwrap().clone(), vec![None]);
    }

    #[tokio::test]
    async fn a_way_scored_risky_is_replaced_too_but_not_by_a_worse_one() {
        let playback = queued(7, &[]);
        let session = playback.snapshot();
        let low = MixWay { to: 4, score: 0.1, ..MixWay::default() };
        // A run of 3 into 4 by a way scored risky.
        let run = MixSegment {
            key: "run".into(),
            seconds: 600.0,
            cues: [3, 4]
                .iter()
                .enumerate()
                .map(|(k, &track_id)| stelly_core::api::MixCue {
                    own: None,
                    track_id,
                    enters: k as f64 * 300.0,
                    leaves: (k + 1) as f64 * 300.0,
                    transition: (k == 0).then_some((280.0, 300.0)),
                    swap: (k == 0).then_some(290.0),
                })
                .collect(),
            ways: vec![low],
            ..MixSegment::default()
        };
        assert!(playback.mix(session.queue_version, session.index, vec![run], Vec::new(), Vec::new()));
        assert_eq!(playback.snapshot().join(2), Some(stelly_core::session::Join::Mixed));
        let fake = Arc::new(Fake::scoring(OK_FROM - 0.01));
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.asked().len(), 1);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7], "nothing that goes ok, nothing changed");
    }

    #[tokio::test]
    async fn auto_leaves_a_locked_track_alone() {
        let playback = queued(7, &[]);
        // 4 put in by hand, from a device, and pinned, both cut into.
        send(&playback, Op::Place { track: track(40), at: 3, replace: true });
        send(&playback, Op::Pin { track: 5, on: true });
        assert!(playback.snapshot().locked.contains(&40));
        cuts(&playback, &[(3, CutWhy::Tempo), (40, CutWhy::NoPhrases)]);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert!(fake.asked().is_empty());
        assert_eq!(ids(&playback), vec![1, 2, 3, 40, 5, 6, 7]);
    }

    #[tokio::test]
    async fn auto_never_touches_the_lock_row_or_before() {
        // Every way in cut; rows 1 and 2 locked by time, 3 and 4 within
        // reach, 5 on too far ahead.
        let all: Vec<(i64, CutWhy)> = (1..7).map(|id| (id, CutWhy::NoPhrases)).collect();
        let playback = queued(7, &all);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        let before = |fake: &Fake| fake.asked().iter().map(|(before, _, _)| *before).collect::<Vec<_>>();
        assert_eq!(before(&fake), vec![3], "the earliest first");
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5, 6, 7]);

        // The mixer lays the new queue out, 3 mixing into 101, 101 cut into
        // 5: the next row is fixed.
        let all: Vec<(i64, CutWhy)> = [1, 2, 101, 5, 6].iter().map(|&id| (id, CutWhy::NoPhrases)).collect();
        cuts(&playback, &all);
        settle().await;
        assert_eq!(before(&fake), vec![3, 101]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 6, 7]);
        assert_eq!(playback.snapshot().undo_len, 2);

        // Laid out again, 101 mixes into 102, but 102 is cut into 6: that
        // row, too far ahead, is left.
        let all: Vec<(i64, CutWhy)> = [1, 2, 102, 6].iter().map(|&id| (id, CutWhy::NoPhrases)).collect();
        cuts(&playback, &all);
        settle().await;
        assert_eq!(fake.asked().len(), 2);

        // Played on into the second track: the lock row moves on with it,
        // and the row that comes into reach is looked at.
        send(&playback, Op::Jump { index: 1 });
        settle().await;
        let session = playback.snapshot();
        assert_eq!(session.lock_row(session.position), 3);
        assert_eq!(before(&fake), vec![3, 101, 102]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 103, 7]);
    }

    #[tokio::test]
    async fn auto_with_nothing_better_leaves_the_cut_and_does_not_ask_again() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::default());
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.asked().len(), 1);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7], "the cut stands");

        // Neither a position reported, nor the mixer laying out the same
        // queue again, asks again.
        send(&playback, Op::Seek { position: 5.0 });
        cuts(&playback, &[(3, CutWhy::Tempo), (6, CutWhy::NoPhrases)]);
        settle().await;
        assert_eq!(fake.asked().len(), 1);

        // The queue moved, and laid out again: asked again.
        send(&playback, Op::Append { tracks: vec![track(8)], group: None });
        settle().await;
        assert_eq!(fake.asked().len(), 1, "not before the mixer has looked at the new queue");
        cuts(&playback, &[(3, CutWhy::Tempo)]);
        settle().await;
        assert_eq!(fake.asked().len(), 2);
    }

    #[tokio::test]
    async fn a_stale_auto_edit_is_dropped_and_tried_on_the_next_change() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::scoring(0.6));
        // While the first bridge is found, a device puts a track at the end.
        *fake.meanwhile.lock().unwrap() = {
            let playback = playback.clone();
            Some(Box::new(move || send(&playback, Op::Append { tracks: vec![track(8)], group: None })))
        };
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.asked().len(), 1, "refused as stale");
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7, 8], "nothing lost, nothing swapped");
        // Tried again once the mixer has laid the new queue out.
        cuts(&playback, &[(3, CutWhy::Tempo)]);
        settle().await;
        let asked = fake.asked();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[1].2, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        // Nothing lost: the listener's track, and Auto's, the second time.
        assert_eq!(ids(&playback), vec![1, 2, 3, 102, 5, 6, 7, 8]);
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("Auto replaced t4"));
        assert_eq!(playback.snapshot().undo_len, 1);
    }

    #[tokio::test]
    async fn a_listeners_edit_after_a_layout_makes_auto_wait_for_the_next() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        send(&playback, Op::Append { tracks: vec![track(8)], group: None });
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert!(fake.asked().is_empty(), "the cut was laid out for the queue before");
        cuts(&playback, &[(3, CutWhy::Tempo)]);
        settle().await;
        assert_eq!(fake.asked().len(), 1);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5, 6, 7, 8]);
    }

    #[tokio::test]
    async fn auto_swaps_a_gap_once_for_each_track_played() {
        // 4 cuts into 5, row 4: the last row within reach.
        let playback = queued(7, &[(4, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 101, 6, 7]);
        // Laid out again, and again, 4 still does not mix into Auto's pick:
        // it is left, not swapped back and forth.
        for _ in 0..3 {
            cuts(&playback, &[(4, CutWhy::Tempo)]);
            send(&playback, Op::Seek { position: 1.0 });
            settle().await;
        }
        assert_eq!(fake.asked().len(), 1);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 101, 6, 7]);

        // Played on into the next track: tried once more, never offering
        // the track it took out.
        send(&playback, Op::Jump { index: 1 });
        cuts(&playback, &[(4, CutWhy::Tempo)]);
        settle().await;
        let asked = fake.asked();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[1].2, vec![1, 2, 3, 4, 101, 6, 7, 5]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 102, 6, 7]);
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("Auto replaced t101"));
    }

    #[tokio::test]
    async fn auto_leaves_cuts_no_swap_can_fix() {
        // A run full, and a cut for another track's analysis: swapping row
        // 3 or 4 would not mix them.
        let playback = queued(7, &[(3, CutWhy::RunFull), (4, CutWhy::NotAnalysed(4))]);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert!(fake.asked().is_empty());
        // A cut for the track itself not being analysed is swapped.
        cuts(&playback, &[(3, CutWhy::NotAnalysed(4))]);
        settle().await;
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5, 6, 7]);
    }

    #[tokio::test]
    async fn a_row_locked_while_its_bridge_is_found_is_left() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::scoring(0.6));
        // Played on meanwhile: row 3 is the lock row now.
        *fake.meanwhile.lock().unwrap() = {
            let playback = playback.clone();
            Some(Box::new(move || send(&playback, Op::Jump { index: 1 })))
        };
        let _keeper = auto(&playback, &fake).await;
        assert_eq!(fake.asked().len(), 1);
        let session = playback.snapshot();
        assert!(session.is_locked(3, session.position));
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(session.undo_len, 0);
    }

    #[tokio::test]
    async fn auto_turned_off_while_a_bridge_is_found_changes_nothing() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::scoring(0.6));
        *fake.meanwhile.lock().unwrap() = {
            let playback = playback.clone();
            Some(Box::new(move || send(&playback, Op::Auto { on: false })))
        };
        let keeper = auto(&playback, &fake).await;
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[tokio::test]
    async fn a_cut_picked_or_out_of_a_track_playing_whole_is_left() {
        let playback = queued(7, &[(3, CutWhy::Picked), (4, CutWhy::Playing)]);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert!(fake.asked().is_empty());
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[tokio::test]
    async fn auto_off_changes_nothing() {
        let playback = queued(7, &[(3, CutWhy::Tempo)]);
        let fake = Arc::new(Fake::scoring(0.6));
        let keeper = {
            let (playback, fake) = (playback.clone(), fake.clone());
            tokio::spawn(async move { run(&playback, &*fake).await })
        };
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it returns at once").unwrap();
        assert!(fake.asked().is_empty());
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[tokio::test]
    async fn auto_leaves_a_mix_segment_whole_while_the_queue_is_not_mixed() {
        // 4 into 5, risky, by the segment's own plan: nothing would lay
        // its rows out again were 5 swapped.
        let playback = with_segment(0.1);
        let fake = Arc::new(Fake::scoring(0.6));
        let _keeper = auto(&playback, &fake).await;
        assert!(fake.asked().is_empty());
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn one_auto_keeper_per_session() {
        let playback = Playback::new();
        assert!(playback.claim_auto());
        assert!(!playback.claim_auto());
        playback.release_auto();
        assert!(playback.claim_auto());
    }
}
