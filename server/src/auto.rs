//! Auto: with `Session::auto` on, the server swaps a track still to come
//! that the queue cannot mix into well for one it can, while there is time.
//!
//! One keeper per session, started when a device turns Auto on and ending
//! when one turns it off, as the endless keeper and the mixer are. Every
//! time the session changes it looks at the rows past the lock row, see
//! `Session::lock_row`, that start within `STEER_AHEAD`, earliest first. A
//! row whose way in is risky, see `mixing::level`, and that nobody holds,
//! see `Session::is_locked`, is replaced by the track that goes best
//! between its neighbours, when that goes at least ok, as an edit of the
//! server's own the listener can undo, see `Playback::edit`. One row per
//! change: the queue changed is looked at again.
//!
//! A cut the listener picked, or one out of a track playing whole, is left
//! as it is: no other track would mix there. A pair that found nothing, or
//! whose edit was refused, is not asked about again until the queue or the
//! track playing moves; a track Auto put in is not replaced by Auto again,
//! the mixer not having laid the queue out with it yet when it is first
//! looked at, which would otherwise swap it straight back out.

use crate::playback::Playback;
use crate::AppState;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::catalogue::RemoteTrack;
use stelly_core::mixing::{level, CutWhy, Level, OK_FROM, UNKNOWN_LENGTH};
use stelly_core::session::{Op, Session, STEER_AHEAD};

/// How far a tempo may move, in percent, as `/api/mix/between` lets it by
/// default.
const STRETCH: f64 = 6.0;

/// How many bridges are weighed: the best that has a row in the space is
/// taken.
const BRIDGES: usize = 10;

/// What Auto needs from the rest of the server, which its tests stand in
/// for.
pub(crate) trait AutoHands: Sync {
    /// The track that goes best between `before` and `after`, or after
    /// `before` when nothing follows, none of `exclude`, with how well, see
    /// `bridges::combined`; none when nothing goes there.
    fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>) -> impl Future<Output = Option<(RemoteTrack, f64)>> + Send;
}

/// The server's own hands.
struct Server {
    state: AppState,
}

impl AutoHands for Server {
    async fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>) -> Option<(RemoteTrack, f64)> {
        let service = self.state.hub.mix().clone();
        let mix = service.mix().await.ok()?;
        let ask = crate::bridges::Ask {
            from: Some(before),
            to: after,
            stretch: STRETCH,
            limit: BRIDGES,
            except: exclude.into_iter().collect(),
            only: None,
        };
        let found = tokio::task::spawn_blocking(move || {
            let scale = service.scale(&mix);
            crate::bridges::between(&mix, scale, &ask)
        })
        .await
        .ok()?
        .ok()?;
        let scored: Vec<(i64, f64)> = found
            .iter()
            .filter(|bridge| bridge.fits(true, after.is_some()))
            .map(|bridge| {
                let score = crate::bridges::combined(bridge.into.as_ref().map(|way| way.score), bridge.out.as_ref().map(|way| way.score));
                (bridge.track_id, score)
            })
            .collect();
        let ids: Vec<i64> = scored.iter().map(|(id, _)| *id).collect();
        let rows = crate::routes::on_space(&self.state, move |space| space.tracks(&ids)).await.ok()?;
        scored.into_iter().find_map(|(id, score)| {
            let row = rows.iter().find(|track| track.track_id == id)?;
            Some((row.as_remote(), score))
        })
    }
}

/// Keep `user_id`'s queue on Auto for as long as it is, unless a keeper
/// already does.
pub fn keep(state: AppState, user_id: i64) {
    let playback = state.playback.of(user_id);
    if !playback.claim_auto() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, &Server { state }).await;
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
    // The tracks Auto put in, never swapped out again by it.
    let mut placed: HashSet<i64> = HashSet::new();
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
        if let Some(row) = risky(&session, &tried, &placed) {
            let (before, old) = (&session.queue[row - 1], &session.queue[row]);
            let after = session.queue.get(row + 1).map(|track| track.id);
            let exclude = session.queue.iter().map(|track| track.id).collect();
            let found = hands.bridge(before.id, after, exclude).await;
            let landed = match found {
                Some((track, score)) if score >= OK_FROM => {
                    let id = track.id;
                    let op = Op::Place { track, at: row, replace: true };
                    let landed = playback.edit(op, format!("Auto replaced {}", old.title), session.queue_version);
                    if landed {
                        placed.insert(id);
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

/// The earliest row Auto may fix: past the lock row, starting within
/// `STEER_AHEAD`, held by nobody, put in by someone other than Auto, and
/// mixed into riskily, by a cut that is not the listener's or out of a
/// track playing whole, the pair not tried already.
fn risky(session: &Session, tried: &HashSet<(i64, i64)>, placed: &HashSet<i64>) -> Option<usize> {
    let position = session.position;
    // When each row starts, from now.
    let mut start = -position;
    for row in session.index..session.queue.len() {
        if start > STEER_AHEAD {
            break;
        }
        start += session.length(row).unwrap_or(UNKNOWN_LENGTH);
        // Past the lock row, and held by nobody.
        if session.is_locked(row, position) {
            continue;
        }
        let (before, track) = (&session.queue[row - 1], &session.queue[row]);
        if placed.contains(&track.id) || tried.contains(&(before.id, track.id)) {
            continue;
        }
        let (way, cut) = session.way_into(row);
        if matches!(cut, Some(CutWhy::Picked | CutWhy::Playing)) {
            continue;
        }
        if level(way, cut) == Level::Risky {
            return Some(row);
        }
    }
    None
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
        playback.command(&device(), Command { op, queue_version }).unwrap();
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
        async fn bridge(&self, before: i64, after: Option<i64>, exclude: Vec<i64>) -> Option<(RemoteTrack, f64)> {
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
        send(&playback, Op::Load { tracks: (1..=n).map(track).collect(), index: 0, group: None });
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

        // The mixer has not laid the new track out yet, the old cut still
        // standing: Auto leaves its own track be.
        send(&playback, Op::Seek { position: 1.0 });
        settle().await;
        assert_eq!(fake.asked().len(), 1);

        // Off, it stops.
        send(&playback, Op::Auto { on: false });
        tokio::time::timeout(Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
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

        // The mixer lays the new queue out, 101 cut into 5 too: the next
        // row is fixed, 101 left as Auto put it in.
        let all: Vec<(i64, CutWhy)> = [1, 2, 3, 101, 5, 6].iter().map(|&id| (id, CutWhy::NoPhrases)).collect();
        cuts(&playback, &all);
        settle().await;
        assert_eq!(before(&fake), vec![3, 101]);
        assert_eq!(ids(&playback), vec![1, 2, 3, 101, 102, 6, 7]);
        assert_eq!(playback.snapshot().undo_len, 2);

        // The mixer finds every way in cut still; the row after Auto's two,
        // too far ahead, is left.
        let all: Vec<(i64, CutWhy)> = [1, 2, 3, 101, 102, 6].iter().map(|&id| (id, CutWhy::NoPhrases)).collect();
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

        // The queue moved: asked again.
        send(&playback, Op::Append { tracks: vec![track(8)], group: None });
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
        let asked = fake.asked();
        assert_eq!(asked.len(), 2, "refused as stale, then tried again on the queue changed");
        assert_eq!(asked[1].2, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        // Nothing lost: the listener's track, and Auto's, the second time.
        assert_eq!(ids(&playback), vec![1, 2, 3, 102, 5, 6, 7, 8]);
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("Auto replaced t4"));
        assert_eq!(playback.snapshot().undo_len, 1);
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

    #[test]
    fn one_auto_keeper_per_session() {
        let playback = Playback::new();
        assert!(playback.claim_auto());
        assert!(!playback.claim_auto());
        playback.release_auto();
        assert!(playback.claim_auto());
    }
}
