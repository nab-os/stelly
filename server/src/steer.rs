//! Steer: with `Session::steer` lit, the server keeps reshaping what is
//! unlocked ahead so the energy goes calmer, holds, or goes higher.
//!
//! One keeper per session, started when a device lights a steer and ending
//! when one puts it out, as the Auto keeper is. Every time the session
//! changes it looks at the window: the rows past the lock row, see
//! `Session::lock_row`, that start within `STEER_AHEAD`, and past the row
//! steered last, see `Session::steered_to`. The window is split into runs of
//! rows nobody holds, see `Session::is_locked`, each between two rows kept
//! where they are: a locked row, the lock row, the row steered last, the row
//! just past the window, the queue's last row, which is never steered, or a
//! mix segment's row while the queue is not mixed, see `Session::holds_mix`.
//! The earliest run not tried yet is walked anew from the row before it, see
//! `Recipe::Steer`, as many tracks as it holds, and put in its place as one
//! edit of the server's own the listener can undo, see `Playback::edit`;
//! then how far steering has got is recorded, see `Op::Steered`, so those
//! rows are not steered again as the night moves on.
//!
//! The edit lands only while the steer is the same, the track playing has
//! not moved, and none of the rows replaced has been locked meanwhile, see
//! `Playback::edit_if`. A run whose walk came short or whose edit was
//! refused is not tried again until the queue, the track playing or the
//! steer moves. A track a steer took out and an undo put back is kept
//! where it is for as long as that steer is lit: the listener wanted it
//! back, and steering it out again would make the undo for nothing.

use crate::playback::Playback;
use std::sync::Arc;
use crate::AppState;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::api::{GenerateRequest, Recipe};
use stelly_core::catalogue::RemoteTrack;
use stelly_core::session::{Op, Session, Steer, STEER_AHEAD};

/// The artist penalty, the app's default, as the endless keeper uses.
const PENALTY: f32 = 0.10;

/// What Steer needs from the rest of the server, which its tests stand in
/// for.
pub(crate) trait SteerHands: Sync {
    /// Up to `count` tracks walked by `recipe`, none of `exclude`.
    fn walk(&self, recipe: Recipe, count: usize, exclude: Vec<i64>) -> impl Future<Output = Vec<RemoteTrack>> + Send;
}

/// The server's own hands, for one listener.
struct Server {
    state: AppState,
    playback: Arc<Playback>,
}

impl SteerHands for Server {
    async fn walk(&self, recipe: Recipe, count: usize, exclude: Vec<i64>) -> Vec<RemoteTrack> {
        let (state, user_id) = (&self.state, self.playback.acts_for());
        // The walk starts on its seed, which is queued, so one more.
        let request = GenerateRequest {
            recipe,
            count: count + 1,
            penalty: PENALTY,
            weights: state.hub.tuning(user_id).await.unwrap_or_default(),
            exclude,
            best: false,
        };
        match crate::routes::generate_for(state, user_id, request).await {
            Ok(steps) => crate::routes::with_lengths(state, &self.playback, steps.iter().take(count).map(|step| step.track.as_remote()).collect()).await,
            Err(err) => {
                eprintln!("steer: walking for user {user_id} failed: {}", err.message());
                Vec::new()
            }
        }
    }
}

/// Keep steering `playback`'s queue for as long as a steer is lit, unless a
/// keeper already does.
pub fn keep(state: AppState, playback: Arc<Playback>) {
    if !playback.claim_steer() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, &Server { state, playback: playback.clone() }).await;
        playback.release_steer();
    });
}

/// The button's words for a steer.
fn words(steer: Steer) -> &'static str {
    match steer {
        Steer::Calmer => "calmer",
        Steer::Hold => "hold",
        Steer::More => "more energy",
    }
}

/// What a steer's edit is undone as: "Steer: calmer, 2 tracks".
fn label(steer: Steer, count: usize) -> String {
    format!("Steer: {}, {count} track{}", words(steer), if count == 1 { "" } else { "s" })
}

/// The keeper's loop: every time the session changes, steer the earliest
/// run of the window it may, until the steer is put out.
pub(crate) async fn run(playback: &Playback, hands: &impl SteerHands) {
    let mut changes = playback.subscribe();
    // The runs, by the tracks either side, whose walk came short or whose
    // edit was refused, as of the queue, row playing and steer they were
    // tried at.
    let mut tried: HashSet<(i64, i64)> = HashSet::new();
    let mut tried_at: Option<(u64, usize, Steer)> = None;
    // The tracks steered out of the queue under the steer lit, which an
    // undo may put back.
    let mut replaced: HashSet<i64> = HashSet::new();
    let mut replaced_for: Option<Steer> = None;
    loop {
        let session = playback.snapshot();
        let Some(steer) = session.steer else { return };
        let at = (session.queue_version, session.index, steer);
        if tried_at != Some(at) {
            tried.clear();
            tried_at = Some(at);
        }
        if replaced_for != Some(steer) {
            replaced.clear();
            replaced_for = Some(steer);
        }
        if let Some((a, b)) = next_run(&session, &tried, &replaced) {
            let count = b - a - 1;
            let recipe = Recipe::Steer { seed: session.queue[a].id, steer, from_energy: None };
            let exclude = session.queue.iter().map(|track| track.id).collect();
            let mut tracks = hands.walk(recipe, count, exclude).await;
            tracks.truncate(count);
            let last = tracks.last().map(|track| track.id);
            let landed = match last {
                Some(last) if tracks.len() == count => {
                    let op = Op::Fill { from: a, to: b, tracks, kind: None };
                    // The same steer, the same track playing, and none of the
                    // rows replaced locked since: played on, one may be.
                    let still = |now: &Session| {
                        now.steer == Some(steer) && now.index == session.index && (a + 1..b).all(|row| !now.is_locked(row, now.position))
                    };
                    let landed = playback.edit_if(op, label(steer, count), session.queue_version, still);
                    if landed {
                        replaced.extend(session.queue[a + 1..b].iter().map(|track| track.id));
                        playback.steered(steer, last);
                    }
                    landed
                }
                _ => false,
            };
            if !landed {
                tried.insert((session.queue[a].id, session.queue[b].id));
            }
            // Looked at again at once: the queue changed, or the next run.
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// The earliest run of the window not tried yet, as the rows `a` and `b`
/// kept either side of it: everything strictly between is unlocked, and
/// not a track steered out before, see `run`.
fn next_run(session: &Session, tried: &HashSet<(i64, i64)>, replaced: &HashSet<i64>) -> Option<(usize, usize)> {
    let position = session.position;
    let kept = |row: usize| session.is_locked(row, position) || session.holds_mix(row) || replaced.contains(&session.queue[row].id);
    let last = session.queue.len().checked_sub(1)?;
    let steered = session.steered_to.and_then(|id| session.queue.iter().position(|track| track.id == id));
    let first = session.lock_row(position).max(steered.unwrap_or(0)) + 1;
    // Past the window's last row: the first that starts beyond
    // `STEER_AHEAD` from now.
    let mut end = session.index;
    for (row, start) in (session.index..=last).zip(session.row_starts(position)) {
        if start > STEER_AHEAD {
            break;
        }
        end = row + 1;
    }
    // The queue's last row is kept: a fill needs a row either side.
    let end = end.min(last);
    let mut row = first;
    while row < end {
        if kept(row) {
            row += 1;
            continue;
        }
        let a = row - 1;
        let mut b = row;
        while b < end && !kept(b) {
            b += 1;
        }
        if !tried.contains(&(session.queue[a].id, session.queue[b].id)) {
            return Some((a, b));
        }
        row = b + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use stelly_core::session::Command;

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

    /// What a walk was asked: the recipe, how many, and what not to put in.
    type Asked = (Recipe, usize, Vec<i64>);

    /// The server's hands as the tests have them: each walk `count` new
    /// tracks, numbered on from 100; what it was asked kept, and `meanwhile`
    /// done once while the first is asked.
    #[derive(Default)]
    struct Fake {
        /// How many tracks fewer than asked a walk gives.
        short: usize,
        asked: Mutex<Vec<Asked>>,
        given: Mutex<i64>,
        meanwhile: Mutex<Option<Meanwhile>>,
    }

    impl Fake {
        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }

        fn counts(&self) -> Vec<usize> {
            self.asked().iter().map(|(_, count, _)| *count).collect()
        }
    }

    impl SteerHands for Fake {
        async fn walk(&self, recipe: Recipe, count: usize, exclude: Vec<i64>) -> Vec<RemoteTrack> {
            self.asked.lock().unwrap().push((recipe, count, exclude));
            if let Some(meanwhile) = self.meanwhile.lock().unwrap().take() {
                meanwhile();
            }
            let mut given = self.given.lock().unwrap();
            (0..count.saturating_sub(self.short))
                .map(|_| {
                    *given += 1;
                    track(100 + *given)
                })
                .collect()
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    /// Tracks 1 to `n`, 300 seconds each, paused at the start of the first:
    /// rows 0 to 2 are locked by time, rows 3 and 4 start within
    /// `STEER_AHEAD`.
    fn queued(n: i64) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: (1..=n).map(track).collect(), index: 0, group: None, what: None, on: false });
        send(&playback, Op::Pause);
        playback
    }

    async fn steer(playback: &Arc<Playback>, fake: &Arc<Fake>, steer: Steer) -> tokio::task::JoinHandle<()> {
        send(playback, Op::Steer { steer: Some(steer) });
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

    fn walked(seed: i64, steer: Steer) -> Recipe {
        Recipe::Steer { seed, steer, from_energy: None }
    }

    #[tokio::test]
    async fn steer_reshapes_the_unlocked_rows_ahead_in_one_labelled_edit() {
        let playback = queued(8);
        assert_eq!(playback.snapshot().lock_row(0.0), 2);
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        assert_eq!(fake.asked(), vec![(walked(3, Steer::Calmer), 2, vec![1, 2, 3, 4, 5, 6, 7, 8])]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 6, 7, 8]);
        let session = playback.snapshot();
        assert_eq!(session.undo_top.as_deref(), Some("Steer: calmer, 2 tracks"));
        assert_eq!(session.undo_len, 1);
        assert_eq!(session.steered_to, Some(102));
        assert!(!session.locked.contains(&101), "the server's, not put in by hand");

        // Undone, the rows come back, and are not steered out again.
        send(&playback, Op::Undo);
        settle().await;
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(fake.asked().len(), 1);
    }

    #[test]
    fn a_steers_label_counts_its_tracks() {
        assert_eq!(label(Steer::Hold, 1), "Steer: hold, 1 track");
        assert_eq!(label(Steer::More, 3), "Steer: more energy, 3 tracks");
    }

    #[tokio::test]
    async fn steer_leaves_a_mix_segment_whole_while_the_queue_is_not_mixed() {
        // Rows 3 and 4, the window, are the segment's.
        let playback = with_segment(0.6);
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        assert!(fake.asked().is_empty());
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7]);
    }

    #[tokio::test]
    async fn steer_keeps_locked_rows_where_they_are() {
        let playback = queued(8);
        // 4 pinned: row 3 held, in a window of rows 3 and 4.
        send(&playback, Op::Pin { track: 4, on: true });
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::More).await;
        // Row 3 held: the run is row 4 alone, between 4 and 6.
        assert_eq!(fake.asked(), vec![(walked(4, Steer::More), 1, vec![1, 2, 3, 4, 5, 6, 7, 8])]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 101, 6, 7, 8]);
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("Steer: more energy, 1 track"));

        // A track put in by hand is kept too: played on a track, the
        // window is rows 4 and 5.
        let fake = Arc::new(Fake::default());
        let playback = queued(9);
        send(&playback, Op::Place { track: track(40), at: 4, replace: true });
        send(&playback, Op::Jump { index: 1 });
        send(&playback, Op::Pause);
        let _keeper = steer(&playback, &fake, Steer::Hold).await;
        // Past lock row 3, row 4 (40, by hand) kept, row 5 walked from it.
        let session = playback.snapshot();
        assert_eq!(session.lock_row(session.position), 3);
        assert_eq!(fake.asked().iter().map(|(recipe, count, _)| (recipe.clone(), *count)).collect::<Vec<_>>(), vec![(walked(40, Steer::Hold), 1)]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 40, 101, 7, 8, 9]);
    }

    #[tokio::test]
    async fn steer_never_touches_the_lock_row_or_before() {
        let playback = queued(8);
        let fake = Arc::new(Fake::default());
        // Played on meanwhile, into the second track: row 3 is the lock row
        // now, and the edit for rows 3 and 4 does not land.
        *fake.meanwhile.lock().unwrap() = {
            let playback = playback.clone();
            Some(Box::new(move || {
                send(&playback, Op::Jump { index: 1 });
                send(&playback, Op::Pause);
            }))
        };
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        let session = playback.snapshot();
        assert_eq!(session.lock_row(session.position), 3);
        // Asked again from the new lock row: rows 4 and 5.
        assert_eq!(fake.counts(), vec![2, 2]);
        assert_eq!(fake.asked()[1].0, walked(4, Steer::Calmer));
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 103, 104, 7, 8]);
        assert_eq!(session.undo_len, 1);
    }

    #[tokio::test]
    async fn a_lit_steer_carries_on_as_the_night_moves() {
        let playback = queued(9);
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::More).await;
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 6, 7, 8, 9]);

        // A position reported changes nothing more.
        send(&playback, Op::Seek { position: 0.0 });
        settle().await;
        assert_eq!(fake.asked().len(), 1);

        // Five minutes on: only row 5, newly in reach, is steered, on from
        // the last track steered.
        send(&playback, Op::Jump { index: 1 });
        send(&playback, Op::Pause);
        settle().await;
        assert_eq!(fake.asked().len(), 2);
        assert_eq!((fake.asked()[1].0.clone(), fake.asked()[1].1), (walked(102, Steer::More), 1));
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 103, 7, 8, 9]);
        let session = playback.snapshot();
        assert_eq!(session.steered_to, Some(103));
        assert_eq!(session.undo_len, 2);

        // Another way lit: steered again from the lock row.
        send(&playback, Op::Steer { steer: Some(Steer::Calmer) });
        settle().await;
        assert_eq!((fake.asked()[2].0.clone(), fake.asked()[2].1), (walked(101, Steer::Calmer), 2));
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 104, 105, 7, 8, 9]);
    }

    #[tokio::test]
    async fn a_steered_track_swapped_by_auto_is_not_steered_again() {
        let playback = queued(8);
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::More).await;
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 6, 7, 8]);
        // Auto swaps the last track steered for one it can mix into.
        let queue_version = playback.snapshot().queue_version;
        assert!(playback.edit(Op::Place { track: track(50), at: 4, replace: true }, "Auto replaced t102".into(), queue_version));
        settle().await;
        assert_eq!(fake.asked().len(), 1, "the stretch is not walked again");
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 50, 6, 7, 8], "Auto's track stays");
        let session = playback.snapshot();
        assert_eq!(session.steered_to, Some(50));
        assert_eq!(session.undo_top.as_deref(), Some("Auto replaced t102"));
    }

    #[tokio::test]
    async fn steer_with_auto_off_keeps_the_queue_length() {
        // The window runs past the queue's end: its last row is kept.
        let playback = queued(5);
        let fake = Arc::new(Fake::default());
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        assert_eq!(fake.counts(), vec![1]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 5]);

        // A walk that comes short changes nothing, and is not asked again
        // until the queue moves.
        let playback = queued(8);
        let fake = Arc::new(Fake { short: 1, ..Fake::default() });
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        assert_eq!(fake.counts(), vec![2]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 4, 5, 6, 7, 8]);
        send(&playback, Op::Seek { position: 0.0 });
        settle().await;
        assert_eq!(fake.counts(), vec![2]);
    }

    #[tokio::test]
    async fn steer_off_stops() {
        let playback = queued(8);
        let fake = Arc::new(Fake::default());
        let keeper = steer(&playback, &fake, Steer::Hold).await;
        assert_eq!(fake.asked().len(), 1);
        send(&playback, Op::Steer { steer: None });
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
        send(&playback, Op::Jump { index: 2 });
        settle().await;
        assert_eq!(fake.asked().len(), 1);

        // Never lit, it returns at once.
        let playback = queued(8);
        let fake = Arc::new(Fake::default());
        let keeper = {
            let (playback, fake) = (playback.clone(), fake.clone());
            tokio::spawn(async move { run(&playback, &*fake).await })
        };
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it returns at once").unwrap();
        assert!(fake.asked().is_empty());
    }

    #[tokio::test]
    async fn a_stale_steer_edit_is_tried_again() {
        let playback = queued(8);
        let fake = Arc::new(Fake::default());
        // While the first walk is made, a device puts a track at the end.
        *fake.meanwhile.lock().unwrap() = {
            let playback = playback.clone();
            Some(Box::new(move || send(&playback, Op::Append { tracks: vec![track(9)], group: None })))
        };
        let _keeper = steer(&playback, &fake, Steer::Calmer).await;
        let asked = fake.asked();
        assert_eq!(asked.len(), 2, "refused as stale, then tried again on the new queue");
        assert_eq!(asked[1].2, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
        // Nothing lost: the listener's track, and Steer's, the second time.
        assert_eq!(ids(&playback), vec![1, 2, 3, 103, 104, 6, 7, 8, 9]);
        let session = playback.snapshot();
        assert_eq!(session.undo_top.as_deref(), Some("Steer: calmer, 2 tracks"));
        assert_eq!(session.undo_len, 1);
    }

    #[test]
    fn one_steer_keeper_per_session() {
        let playback = Playback::new();
        assert!(playback.claim_steer());
        assert!(!playback.claim_steer());
        playback.release_steer();
        assert!(playback.claim_steer());
    }
}
