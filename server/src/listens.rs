//! What each member of the family listened to: one row per track played,
//! how long it was heard and how it ended, kept raw for whatever is wanted
//! of it later.
//!
//! The session already sees everything this needs: the output's reports of
//! where it is while it plays, and the ops that change the track. A
//! `Tracker` watches one session through them. Heard time is what the
//! position moved by while playing, never more than the time that passed,
//! so a seek forward is not listening.

use anyhow::Result;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Double, Nullable, Text};
use crate::mix::{MixService, Reason};
use std::sync::Arc;
use std::time::Instant;
use stelly_core::session::{Clocked, Op, Played};

/// Within this of the end, or a tenth of the track when that is less, a
/// track was heard to its end.
const FINISH_SLACK: f64 = 15.0;
/// Reports and ops arrive a little late or early: what the position may
/// move past the time that passed, and still count.
const CLOCK_SLACK: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Heard to its end, or near enough.
    Finished,
    /// Another track took its place before the end.
    Skipped,
    /// Nothing took its place: the queue cleared, or the output went.
    Stopped,
}

impl Ended {
    pub fn as_str(self) -> &'static str {
        match self {
            Ended::Finished => "finished",
            Ended::Skipped => "skipped",
            Ended::Stopped => "stopped",
        }
    }
}

/// One track played, once it has stopped being the one playing.
#[derive(Debug, Clone, PartialEq)]
pub struct Listen {
    pub user_id: i64,
    /// The output it played on when it started.
    pub device_id: Option<i64>,
    pub track_id: i64,
    /// Unix seconds.
    pub started_at: i64,
    pub listened_seconds: f64,
    pub track_seconds: Option<f64>,
    pub ended: Ended,
    /// Only its part was, in a dig: neither a listen nor a skip.
    pub part: bool,
}

impl Listen {
    /// Heard half through, or four minutes of it, whichever comes first.
    pub fn played_through(&self) -> bool {
        let half = self.track_seconds.map_or(f64::INFINITY, |seconds| seconds / 2.0);
        !self.part && self.listened_seconds >= half.min(240.0)
    }
}

/// The session as far as listening goes, at one instant.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub index: usize,
    /// The current track and its length.
    pub track: Option<(i64, Option<f64>)>,
    /// Playing, and on an output.
    pub sounding: bool,
    pub output: Option<i64>,
    pub position: f64,
    /// The track is heard by its part.
    pub part: bool,
}

impl Moment {
    pub fn of(clocked: &Clocked) -> Self {
        let session = &clocked.session;
        Moment {
            index: session.index,
            track: session.current().map(|t| (t.id, t.duration.filter(|&d| d > 0).map(|d| d as f64))),
            // Rehearsed, a track is worked on, not listened to.
            sounding: session.playing && session.output.is_some() && session.rehearsal.is_none(),
            output: session.output,
            position: clocked.position(),
            part: session.part_at(session.index).is_some(),
        }
    }

    fn track_id(&self) -> Option<i64> {
        self.track.map(|(id, _)| id)
    }
}

struct Open {
    track_id: i64,
    device_id: Option<i64>,
    started_at: i64,
    track_seconds: Option<f64>,
    listened: f64,
    /// Where it was, and when, at the last op.
    position: f64,
    at: Instant,
    sounding: bool,
    /// The output is gone, with nobody having stopped it: it may well play
    /// on, and be back with the same song.
    away: bool,
    part: bool,
}

/// One session's listen in progress.
#[derive(Default)]
pub struct Tracker {
    open: Option<Open>,
}

impl Tracker {
    /// The output is let go of as it does not answer: the listen waits for it
    /// to be back, or for another track.
    pub fn leaves(&mut self) {
        if let Some(open) = &mut self.open {
            open.away = true;
        }
    }

    /// What was heard of it is counted to `position`, where the output was last
    /// heard of, `at` that instant, and no further until it says otherwise.
    pub fn stops_at(&mut self, position: f64, at: Instant) {
        if let Some(open) = self.open.as_mut().filter(|open| open.sounding) {
            let passed = at.saturating_duration_since(open.at).as_secs_f64();
            open.listened += (position - open.position).clamp(0.0, passed + CLOCK_SLACK);
            open.position = position.max(open.position);
            (open.at, open.sounding) = (at.max(open.at), false);
        }
    }

    /// The session went from `before` to `after` by `op`, at `now`, `unix`
    /// in Unix seconds: the listen it ended, if it ended one.
    pub fn observe(&mut self, user_id: i64, op: &Op, before: &Moment, after: &Moment, now: Instant, unix: i64) -> Option<Listen> {
        let mut closed = None;
        if let Some(open) = &mut self.open {
            // A report says where the output really is; anything else, where
            // the session reckoned it was until then.
            let heard_to = match op {
                Op::Report { .. } if after.track_id() == Some(open.track_id) => after.position,
                _ => before.position,
            };
            let back = open.away && matches!(op, Op::Resume { .. } | Op::Restore { .. }) && after.track_id() == Some(open.track_id);
            // Left in place, the session's clock says nothing of the song.
            let told = matches!(op, Op::Report { .. } | Op::Resume { .. } | Op::Restore { .. });
            let left = open.away && !open.sounding && !told && after.output.is_some() && after.output == open.device_id;
            let heard_to = match () {
                _ if back => after.position,
                _ if left => open.position,
                _ => heard_to,
            };
            if open.sounding || back {
                let passed = now.duration_since(open.at).as_secs_f64();
                open.listened += (heard_to - open.position).clamp(0.0, passed + CLOCK_SLACK);
            }
            let starts_over = match op {
                // A radio from the song playing, which plays on.
                Op::Load { on: true, .. } if after.track_id() == Some(open.track_id) => after.position < before.position,
                Op::Load { .. } | Op::Dig { .. } | Op::Rehearse { .. } | Op::Whole | Op::Back | Op::Jump { .. } | Op::Clear => true,
                Op::Step { .. } => after.index != before.index,
                Op::Ended { index } => *index == before.index,
                Op::Output { device_id: None } => before.output.is_some() && !open.away,
                _ => false,
            };
            if starts_over || after.track_id() != Some(open.track_id) {
                let near_end = open
                    .track_seconds
                    .map_or(matches!(op, Op::Ended { .. }), |seconds| heard_to >= seconds - FINISH_SLACK.min(seconds / 10.0));
                let ended = match () {
                    _ if near_end => Ended::Finished,
                    _ if open.away => Ended::Stopped,
                    _ if after.track.is_none() || matches!(op, Op::Clear | Op::Output { device_id: None }) => Ended::Stopped,
                    _ => Ended::Skipped,
                };
                closed = Some(Listen {
                    user_id,
                    device_id: open.device_id,
                    track_id: open.track_id,
                    started_at: open.started_at,
                    listened_seconds: open.listened,
                    track_seconds: open.track_seconds,
                    ended,
                    part: open.part,
                });
                self.open = None;
            } else if !left {
                open.part = after.part;
                open.position = after.position;
                open.at = now;
                open.sounding = after.sounding;
                open.away &= !after.sounding;
            }
        }
        if self.open.is_none() && after.sounding {
            if let Some((track_id, track_seconds)) = after.track {
                // Playing for a while already, with nobody told.
                let since = if matches!(op, Op::Resume { .. } | Op::Restore { .. }) { after.position } else { 0.0 };
                self.open = Some(Open {
                    track_id,
                    device_id: after.output,
                    started_at: unix - since as i64,
                    track_seconds,
                    listened: since,
                    position: after.position,
                    at: now,
                    sounding: true,
                    away: false,
                    part: after.part,
                });
            }
        }
        closed
    }
}

/// What an output played with its connection gone, see `Played`, told apart
/// from what the session noted by itself: its commands of then may have been
/// carried out all at once when it was back, or not at all.
#[derive(Default)]
pub struct Untold {
    /// The last `Played::number` taken, by device and run of its app.
    taken: std::collections::HashMap<i64, (u64, u64)>,
    /// Listens over as soon as begun, kept until it is known that the output
    /// does not say otherwise.
    brief: Vec<(Instant, Listen)>,
    /// The last ones noted: track and start.
    noted: std::collections::VecDeque<(i64, i64)>,
}

/// A listen shorter than this may be a command carried out late.
const BRIEF: f64 = 2.0;
/// Two starts this close, seconds, are the same one.
const SAME_START: i64 = 30;
/// How long a brief listen waits for the output to say otherwise, and how
/// many listens are remembered to tell what it says from.
const WAITS: std::time::Duration = std::time::Duration::from_secs(30);
const NOTED: usize = 50;

impl Untold {
    /// Note a command `op` of this `run` of `device`'s app, one that tells
    /// what it played, and leave out of that what it told already.
    pub fn take(&mut self, device: i64, run: u64, op: &mut Op) {
        let taken = self.taken.entry(device).or_insert((run, 0));
        if taken.0 != run {
            *taken = (run, 0);
        }
        if let Op::Resume { played, .. } | Op::Restore { played, .. } = op {
            played.retain(|past| past.number > taken.1);
            taken.1 = played.iter().map(|past| past.number).max().unwrap_or(taken.1);
        }
    }

    /// The listens to keep now that `closed` ended, if one did, and the
    /// output `device` has `played` these, their lengths by `seconds`.
    pub fn settle(&mut self, closed: Option<Listen>, played: &[Played], device: i64, seconds: impl Fn(i64) -> Option<f64>, now: Instant, unix: i64) -> Vec<Listen> {
        let mut found: Vec<Listen> = Vec::new();
        for past in played {
            let started_at = unix - past.ago as i64;
            self.brief.retain(|(_, listen)| listen.track_id != past.track);
            let known = |&(track, at): &(i64, i64)| track == past.track && (at - started_at).abs() < SAME_START;
            if !self.noted.iter().any(known) {
                let ended = if past.ended { Ended::Finished } else { Ended::Skipped };
                found.push(Listen { user_id: 0, device_id: Some(device), track_id: past.track, started_at, listened_seconds: past.seconds, track_seconds: seconds(past.track), ended, part: false });
            }
        }
        if let Some(listen) = closed.filter(|listen| !played.iter().any(|past| past.track == listen.track_id)) {
            if listen.listened_seconds < BRIEF && listen.device_id == Some(device) && self.taken.contains_key(&device) {
                self.brief.push((now, listen));
            } else {
                found.push(listen);
            }
        }
        let (over, waiting) = self.brief.drain(..).partition(|(since, _)| now.duration_since(*since) > WAITS);
        self.brief = waiting;
        let over: Vec<(Instant, Listen)> = over;
        found.extend(over.into_iter().map(|(_, listen)| listen));
        self.noted.extend(found.iter().map(|listen| (listen.track_id, listen.started_at)));
        self.noted.drain(..self.noted.len().saturating_sub(NOTED));
        found
    }
}

#[derive(QueryableByName)]
struct Heard {
    #[diesel(sql_type = BigInt)]
    track_id: i64,
    #[diesel(sql_type = BigInt)]
    times: i64,
}

/// How many times each track has played for `user_id` since `since`, in
/// Unix seconds, however long for: a skip still came up.
pub fn heard(conn: &mut SqliteConnection, user_id: i64, since: i64) -> Result<std::collections::HashMap<i64, u32>> {
    let rows: Vec<Heard> = diesel::sql_query(
        "SELECT track_id, COUNT(*) AS times FROM listens WHERE user_id = ? AND started_at >= ? GROUP BY track_id",
    )
    .bind::<BigInt, _>(user_id)
    .bind::<BigInt, _>(since)
    .load(conn)?;
    Ok(rows.into_iter().map(|row| (row.track_id, row.times.clamp(0, u32::MAX as i64) as u32)).collect())
}

/// When each track last played for `user_id`, Unix seconds.
pub fn last(conn: &mut SqliteConnection, user_id: i64) -> Result<std::collections::HashMap<i64, i64>> {
    let rows: Vec<Heard> = diesel::sql_query("SELECT track_id, MAX(started_at) AS times FROM listens WHERE user_id = ? GROUP BY track_id")
        .bind::<BigInt, _>(user_id)
        .load(conn)?;
    Ok(rows.into_iter().map(|row| (row.track_id, row.times)).collect())
}

/// Each time a track was listened to by `user_id`, half a minute or more:
/// which, and when, Unix seconds.
pub fn plays(conn: &mut SqliteConnection, user_id: i64) -> Result<Vec<(i64, i64)>> {
    let rows: Vec<Heard> = diesel::sql_query("SELECT track_id, started_at AS times FROM listens WHERE user_id = ? AND listened_seconds >= 30").bind::<BigInt, _>(user_id).load(conn)?;
    Ok(rows.into_iter().map(|row| (row.track_id, row.times)).collect())
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn store(conn: &mut SqliteConnection, listen: &Listen) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO listens (user_id, device_id, track_id, started_at, listened_seconds, track_seconds, ended)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind::<BigInt, _>(listen.user_id)
    .bind::<Nullable<BigInt>, _>(listen.device_id)
    .bind::<BigInt, _>(listen.track_id)
    .bind::<BigInt, _>(listen.started_at)
    .bind::<Double, _>((listen.listened_seconds * 10.0).round() / 10.0)
    .bind::<Nullable<Double>, _>(listen.track_seconds)
    .bind::<Text, _>(listen.ended.as_str())
    .execute(conn)?;
    Ok(())
}

/// Note what `listen` was: a listen, or a part heard in a dig, which is not
/// brought back for a while.
fn keep(conn: &mut SqliteConnection, listen: &Listen) -> Result<()> {
    if !listen.part {
        return store(conn, listen);
    }
    crate::taste::note(conn, listen.user_id, listen.track_id, stelly_core::api::DigAnswer::Heard, unix_now())
}

/// Tries a listen gets, a minute apart, while the database stays locked.
const LISTEN_TRIES: u32 = 10;

/// Store every listen the sessions end, as they end, off their locks; a
/// track played through is queued for its mix analysis, behind the rest. A
/// listen that finds the database locked is tried again, rather than lost.
pub fn record(db_path: std::path::PathBuf, mut listens: tokio::sync::mpsc::UnboundedReceiver<Listen>, mix: Arc<MixService>) {
    tokio::spawn(async move {
        while let Some(listen) = listens.recv().await {
            let (db_path, mix) = (db_path.clone(), mix.clone());
            tokio::spawn(async move {
                // Stored once, whichever try the queueing takes.
                let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
                for tried in 1..=LISTEN_TRIES {
                    let (db_path, mix, listen, done) = (db_path.clone(), mix.clone(), listen.clone(), done.clone());
                    let stored = tokio::task::spawn_blocking(move || {
                        use std::sync::atomic::Ordering;
                        if !done.load(Ordering::SeqCst) {
                            keep(&mut crate::db::open_for_write(&db_path)?, &listen)?;
                            done.store(true, Ordering::SeqCst);
                        }
                        if listen.played_through() {
                            mix.enqueue(&[listen.track_id], Reason::Played)?;
                        }
                        anyhow::Ok(())
                    })
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|stored| stored);
                    match stored {
                        Ok(()) => return,
                        Err(err) if tried < LISTEN_TRIES && format!("{err:#}").contains("locked") => {
                            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        }
                        Err(err) => return eprintln!("a listen was not recorded: {err:#}"),
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const SONG: Option<(i64, Option<f64>)> = Some((7, Some(200.0)));

    fn at(index: usize, track: Option<(i64, Option<f64>)>, sounding: bool, position: f64) -> Moment {
        Moment { index, track, sounding, output: Some(1), position, part: false }
    }

    /// Feeds a tracker ops at seconds since the start.
    struct Clock {
        tracker: Tracker,
        start: Instant,
        last: Moment,
    }

    impl Clock {
        fn new() -> Self {
            Clock { tracker: Tracker::default(), start: Instant::now(), last: at(0, None, false, 0.0) }
        }

        /// `before` is what the session reckoned just before `op`.
        fn op(&mut self, second: f64, op: Op, before: Moment, after: Moment) -> Option<Listen> {
            let now = self.start + Duration::from_secs_f64(second);
            let listen = self.tracker.observe(1, &op, &before, &after, now, 1000 + second as i64);
            self.last = after;
            listen
        }
    }

    #[test]
    fn heard_to_the_end_is_finished() {
        let mut clock = Clock::new();
        assert!(clock.op(0.0, Op::Play, at(0, SONG, false, 0.0), at(0, SONG, true, 0.0)).is_none());
        clock.op(100.0, Op::Report { index: 0, playing: true, position: 100.0, trouble: None }, at(0, SONG, true, 100.0), at(0, SONG, true, 100.0));
        let next = Some((8, Some(180.0)));
        let listen = clock.op(200.0, Op::Ended { index: 0 }, at(0, SONG, true, 200.0), at(1, next, true, 0.0)).unwrap();
        assert_eq!((listen.track_id, listen.ended, listen.started_at), (7, Ended::Finished, 1000));
        assert!((listen.listened_seconds - 200.0).abs() < 0.01);
        assert!(listen.played_through());
    }

    #[test]
    fn a_seek_forward_is_not_listening() {
        let mut clock = Clock::new();
        clock.op(0.0, Op::Play, at(0, SONG, false, 0.0), at(0, SONG, true, 0.0));
        clock.op(10.0, Op::Seek { position: 150.0 }, at(0, SONG, true, 10.0), at(0, SONG, true, 150.0));
        let listen = clock.op(20.0, Op::Step { delta: 1 }, at(0, SONG, true, 160.0), at(1, Some((8, None)), true, 0.0)).unwrap();
        assert_eq!(listen.ended, Ended::Skipped);
        assert!((listen.listened_seconds - 20.0).abs() < 0.01, "{}", listen.listened_seconds);
        assert!(!listen.played_through());
    }

    #[test]
    fn a_pause_is_not_listening_and_a_stall_is_corrected_by_the_report() {
        let mut clock = Clock::new();
        clock.op(0.0, Op::Play, at(0, SONG, false, 0.0), at(0, SONG, true, 0.0));
        clock.op(30.0, Op::Pause, at(0, SONG, true, 30.0), at(0, SONG, false, 30.0));
        clock.op(500.0, Op::Play, at(0, SONG, false, 30.0), at(0, SONG, true, 30.0));
        // Reckoned 60s in, but the output stalled and says 50.
        clock.op(530.0, Op::Report { index: 0, playing: true, position: 50.0, trouble: None }, at(0, SONG, true, 60.0), at(0, SONG, true, 50.0));
        let listen = clock.op(540.0, Op::Clear, at(0, SONG, true, 60.0), at(0, None, false, 0.0)).unwrap();
        assert_eq!(listen.ended, Ended::Stopped);
        assert!((listen.listened_seconds - 60.0).abs() < 0.01, "{}", listen.listened_seconds);
    }

    #[test]
    fn the_next_listen_starts_with_the_next_track() {
        let mut clock = Clock::new();
        let next = Some((8, Some(180.0)));
        clock.op(0.0, Op::Play, at(0, SONG, false, 0.0), at(0, SONG, true, 0.0));
        clock.op(5.0, Op::Jump { index: 1 }, at(0, SONG, true, 5.0), at(1, next, true, 0.0));
        let listen = clock.op(185.0, Op::Ended { index: 1 }, at(1, next, true, 180.0), at(1, next, false, 180.0)).unwrap();
        assert_eq!((listen.track_id, listen.ended, listen.started_at), (8, Ended::Finished, 1005));
        // The end of the queue: nothing plays, nothing is open.
        assert!(clock.op(200.0, Op::Pause, at(1, next, false, 180.0), at(1, next, false, 180.0)).is_none());
        assert!(clock.tracker.open.is_none());
    }

    /// An output goes quiet at 60 s and is let go of ten seconds later.
    fn gone(clock: &mut Clock) {
        clock.op(0.0, Op::Play, at(0, SONG, false, 0.0), at(0, SONG, true, 0.0));
        clock.tracker.leaves();
        assert!(clock.op(70.0, Op::Output { device_id: None }, at(0, SONG, true, 70.0), at(0, SONG, false, 70.0)).is_none());
    }

    fn resume(position: f64) -> Op {
        Op::Resume { track: 7, index: 0, position, playing: true, row: None, played: vec![], over: false }
    }

    #[test]
    fn a_song_across_an_outage_is_one_listen() {
        let mut clock = Clock::new();
        gone(&mut clock);
        assert!(clock.op(120.0, resume(120.0), at(0, SONG, false, 70.0), at(0, SONG, true, 120.0)).is_none());
        let listen = clock.op(200.0, Op::Ended { index: 0 }, at(0, SONG, true, 200.0), at(1, Some((8, None)), true, 0.0)).unwrap();
        assert_eq!((listen.track_id, listen.ended, listen.started_at), (7, Ended::Finished, 1000));
        assert!((listen.listened_seconds - 200.0).abs() < 0.01, "{}", listen.listened_seconds);
    }

    #[test]
    fn a_song_left_in_an_outage_is_kept_once_another_starts() {
        let mut clock = Clock::new();
        gone(&mut clock);
        let listen = clock.op(300.0, Op::Jump { index: 1 }, at(0, SONG, false, 70.0), at(1, Some((8, None)), true, 0.0)).unwrap();
        assert_eq!((listen.track_id, listen.ended), (7, Ended::Stopped));
        assert!((listen.listened_seconds - 70.0).abs() < 0.01);
        // Stopped by someone, it is over at once.
        let stopped = clock.op(310.0, Op::Output { device_id: None }, at(1, Some((8, None)), true, 10.0), at(1, Some((8, None)), false, 10.0)).unwrap();
        assert_eq!((stopped.track_id, stopped.ended), (8, Ended::Stopped));
    }

    #[test]
    fn a_radio_from_the_song_playing_leaves_it_one_listen() {
        let load = |on| Op::Load { tracks: vec![], index: 0, group: None, what: None, on };
        let mut clock = Clock::new();
        clock.op(0.0, Op::Play, at(3, SONG, false, 0.0), at(3, SONG, true, 0.0));
        assert!(clock.op(50.0, load(true), at(3, SONG, true, 50.0), at(0, SONG, true, 50.0)).is_none());
        // Played again from its start, it is another.
        let first = clock.op(120.0, load(false), at(0, SONG, true, 120.0), at(0, SONG, true, 0.0)).unwrap();
        assert_eq!((first.started_at, first.listened_seconds.round()), (1000, 120.0));
        assert!(clock.op(150.0, load(true), at(0, SONG, true, 30.0), at(0, SONG, true, 0.0)).is_some(), "it could not play on");
    }

    #[test]
    fn a_short_track_stopped_early_is_not_finished() {
        let mut clock = Clock::new();
        let jingle = Some((9, Some(6.0)));
        clock.op(0.0, Op::Play, at(0, jingle, false, 0.0), at(0, jingle, true, 0.0));
        let listen = clock.op(1.0, Op::Clear, at(0, jingle, true, 1.0), at(0, None, false, 0.0)).unwrap();
        assert_eq!(listen.ended, Ended::Stopped);
    }

    #[test]
    fn a_late_ended_for_another_track_ends_nothing() {
        let mut clock = Clock::new();
        clock.op(0.0, Op::Play, at(1, SONG, false, 0.0), at(1, SONG, true, 0.0));
        assert!(clock.op(3.0, Op::Ended { index: 0 }, at(1, SONG, true, 3.0), at(1, SONG, true, 3.0)).is_none());
    }

    #[test]
    fn played_through_is_half_or_four_minutes() {
        let listen = |listened, track| Listen {
            user_id: 1,
            device_id: None,
            track_id: 1,
            started_at: 0,
            listened_seconds: listened,
            track_seconds: track,
            ended: Ended::Skipped,
            part: false,
        };
        assert!(listen(100.0, Some(200.0)).played_through());
        assert!(!listen(99.0, Some(200.0)).played_through());
        assert!(listen(240.0, Some(900.0)).played_through());
        assert!(!listen(200.0, None).played_through());
        assert!(listen(240.0, None).played_through());
        assert!(!Listen { part: true, ..listen(240.0, None) }.played_through());
    }
}
