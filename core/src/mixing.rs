//! A mixed queue laid out: which neighbours are mixed into each other, in
//! runs the server renders as streams, and which are cut, see
//! `Session::mixed`.
//!
//! The server looks at the next stretch of the queue from the track playing,
//! about `HORIZON` of it, and goes from row to row asking whether each track
//! mixes into the next. Those that do are chained into a run, one plan from
//! its first track as a mix segment's is; where two do not, the run ends,
//! the first is cut into the next without a gap, and a new run starts with
//! the next. Whether two mix, and how, is the server's to say, by its ranking
//! of ways and the cut style asked for: here only the walk, so that it is
//! the same wherever it is tested.
//!
//! What is heard is never changed. The stream the current row plays from,
//! a run's or a mix segment's, is kept as it is up to the first track whose
//! way out an edit could still change, as for an edit of a mix segment, see
//! `MixSegment::open_from`: the run goes on from there, and sounds the same
//! as the old one up to where that track starts mixing out, so the player
//! hands over from one to the other without a gap. A plain track already
//! playing stays one, and is cut into the next row, where the first run
//! starts.
//!
//! A track the listener planned as far as, see `Session::plan_until`, takes
//! the layout on to its end when that is further than the horizon.
//!
//! A mix segment's rows that still follow its plan keep the ways it was
//! planned with, which are taken as they come, the segment's own stretch
//! carried on past the horizon too: its stream has them rendered already,
//! and a run that is the segment's own plan is the segment's render.
//!
//! The listener's picks come first, see `Session::picks`: a cut picked
//! between two neighbours ends the run there, and a way picked is the one
//! asked about, over a mix segment's own, should it still fit the run. One
//! that does not is set aside, kept for when it fits again, and the two
//! are mixed or cut as though there were none.

use crate::api::{MixBridge, MixPlan, MixWay};
use crate::session::{GroupKind, Session, MIX_JOINED_UP_TO};
use serde::{Deserialize, Serialize};

/// How far ahead of the listener the queue is mixed, seconds: as far as a
/// render keeps ahead of them.
pub const HORIZON: f64 = 10.0 * 60.0;

/// The longest a track may be, seconds, for Stelly to pick or offer it: past
/// that it is a mix of its own, not a track of a set.
pub const LONGEST_PICK: f64 = 720.0;

/// What a track of no known length is counted as, seconds.
pub const UNKNOWN_LENGTH: f64 = 240.0;

/// How many tracks a run holds at most, unless they are a mix segment's own
/// stretch: a run being heard keeps its first track, which sets its tempo,
/// and grows as the queue plays on, so past this a new run starts, cut into,
/// as a mix carried on that has grown too long is, see `MIX_JOINED_UP_TO`.
pub const RUN_UP_TO: usize = MIX_JOINED_UP_TO;

/// How a transition is rated, for the listener: how sure it is to sound
/// right. In order, the better first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Smooth,
    Ok,
    Risky,
}

/// The score from which a transition is smooth.
pub const SMOOTH_FROM: f64 = 0.5;
/// The score from which a transition is ok, `stelly_mix::set::MIN_TRANSITION`.
pub const OK_FROM: f64 = 0.35;

/// How far apart two keys may be, in steps round the wheel, before they clash.
const KEY_CLASH_OVER: u32 = 2;
/// How far the tempo may move, as a fraction, before it is worth saying.
const TEMPO_JUMP_OVER: f64 = 0.04;

/// The level of a transition: a cut is risky, a way by its score. With
/// neither, nothing says it will go badly, so it is ok.
pub fn level(way: Option<&MixWay>, cut: Option<CutWhy>) -> Level {
    if cut.is_some() {
        return Level::Risky;
    }
    match way {
        Some(way) => level_of_score(way.score),
        None => Level::Ok,
    }
}

/// The level of a score alone, for a candidate scored as a whole.
pub fn level_of_score(score: f64) -> Level {
    if score >= SMOOTH_FROM {
        Level::Smooth
    } else if score >= OK_FROM {
        Level::Ok
    } else {
        Level::Risky
    }
}

/// How a track put between two is rated: as the timeline rates the two
/// transitions it makes once there, each by `level`, the weaker of its way
/// in and its way out. A bridge's own score is their geometric mean, which
/// a great way in lifts over a risky way out; this does not. With neither
/// way it is cut in and out, risky; so is one with no way to a neighbour
/// it has, a track `before` it or `after` it, as it is cut there.
pub fn bridge_level(bridge: &MixBridge, before: bool, after: bool) -> Level {
    if !bridge.fits(before, after) {
        return Level::Risky;
    }
    [&bridge.into, &bridge.out].into_iter().flatten().map(|way| level(Some(way), None)).max().unwrap_or(Level::Risky)
}

/// Why a transition is only ok or risky, in a few words, when something
/// says: a key clash, a tempo jump or why it is cut, else, for a way that
/// scored risky, the blend itself.
pub fn level_why(way: Option<&MixWay>, cut: Option<CutWhy>) -> Option<String> {
    if level(way, cut) == Level::Smooth {
        return None;
    }
    if let Some(way) = way {
        if way.key_steps.is_some_and(|steps| steps > KEY_CLASH_OVER) {
            return Some("key clash".into());
        }
        if way.ratio.is_finite() && way.ratio > 0.0 && (way.ratio - 1.0).abs() > TEMPO_JUMP_OVER {
            // How far the incoming track's tempo moves, as the app words it.
            let percent = ((1.0 / way.ratio - 1.0) * 100.0).round() as i64;
            let sign = if percent < 0 { '\u{2212}' } else { '+' };
            return Some(format!("tempo {sign}{}%", percent.abs()));
        }
    }
    match (cut, way) {
        (Some(why), _) => Some(why.words().to_string()),
        (None, Some(way)) if level_of_score(way.score) == Level::Risky => Some("weak blend".into()),
        _ => None,
    }
}

/// Why a track is cut into the row after it rather than mixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CutWhy {
    /// The track has no mix analysis, or no tempo: the one named, of the
    /// run, the track or the next.
    NotAnalysed(i64),
    /// The next track is too far from the run's tempo to be stretched to it.
    Tempo,
    /// No pair of their phrases goes, or none renders.
    NoPhrases,
    /// The run holds as many tracks as it may.
    RunFull,
    /// The listener picked a cut there.
    Picked,
    /// The way the listener picked does not fit the run.
    PickDoesNotFit,
    /// The track is already playing plainly, so it is cut out of.
    Playing,
    /// The run the track was in would not render.
    RenderFailed,
    /// A reason this build does not know.
    Unknown,
}

impl CutWhy {
    /// The reason, in words.
    pub fn words(self) -> &'static str {
        match self {
            CutWhy::NotAnalysed(_) => "not analysed for mixing",
            CutWhy::Tempo => "tempo too far",
            CutWhy::NoPhrases => "no phrases go together",
            CutWhy::RunFull => "run too long",
            CutWhy::Picked => "cut here by you",
            CutWhy::PickDoesNotFit => "your pick does not fit here",
            CutWhy::Playing => "playing whole, mixed from the next",
            CutWhy::RenderFailed => "the mix could not be made",
            CutWhy::Unknown => "no way to mix",
        }
    }
}

impl<'de> Deserialize<'de> for CutWhy {
    /// A reason this build does not know reads as `Unknown`, whatever it
    /// carries, rather than failing the session.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        enum Known {
            NotAnalysed(i64),
            Tempo,
            NoPhrases,
            RunFull,
            Picked,
            PickDoesNotFit,
            Playing,
            RenderFailed,
            Unknown,
        }
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(match serde_json::from_value(value) {
            Ok(Known::NotAnalysed(track)) => CutWhy::NotAnalysed(track),
            Ok(Known::Tempo) => CutWhy::Tempo,
            Ok(Known::NoPhrases) => CutWhy::NoPhrases,
            Ok(Known::RunFull) => CutWhy::RunFull,
            Ok(Known::Picked) => CutWhy::Picked,
            Ok(Known::PickDoesNotFit) => CutWhy::PickDoesNotFit,
            Ok(Known::Playing) => CutWhy::Playing,
            Ok(Known::RenderFailed) => CutWhy::RenderFailed,
            Ok(Known::Unknown) | Err(_) => CutWhy::Unknown,
        })
    }
}

/// The queue's next stretch as the mixer lays it out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Each run's plan, in queue order, of two tracks or more.
    pub runs: Vec<MixPlan>,
    /// The tracks cut into the row after them, and why.
    pub cuts: Vec<(i64, CutWhy)>,
    /// The tracks whose way picked into the row after them was set aside,
    /// not fitting the run.
    pub unfit: Vec<i64>,
    /// The run that holds the current row, when it plays from a stream: its
    /// place in `runs`, and the first of its tracks whose way out this
    /// layout may have changed, all before it being the old stream's.
    pub heard: Option<(usize, usize)>,
}

fn single(track: i64) -> MixPlan {
    MixPlan { tracks: vec![track], ..MixPlan::default() }
}

/// The way a mix segment planned from the row at `row` into the next, when
/// both still follow its plan one after the other.
fn own_way(session: &Session, row: usize) -> Option<&MixWay> {
    let here = session.mixed(row)?;
    let next = session.mixed(row + 1)?;
    if next.group != here.group || next.cue != here.cue + 1 {
        return None;
    }
    match &session.groups.iter().find(|group| group.id == here.group)?.kind {
        GroupKind::Mix(mix) => mix.ways.get(here.cue),
        _ => None,
    }
}

/// Lay the queue out from the current row on, see the module's comment.
/// `way` says how the last track of a run so far goes on into the next one,
/// given the way picked there, said to be the listener's pick, or else the
/// one a mix segment planned there, if any, or why it does not.
pub fn lay_out(session: &Session, mut way: impl FnMut(&MixPlan, i64, Option<&MixWay>, bool) -> Result<MixWay, CutWhy>) -> Layout {
    let queue = &session.queue;
    let index = session.index;
    let mut layout = Layout::default();
    if index >= queue.len() {
        return layout;
    }
    let length = |row: usize| session.length(row).unwrap_or(UNKNOWN_LENGTH);

    // Where the queue stands: the run starts with what is heard, as far as
    // it is to stay as it is, and the row it gets to.
    let (mut run, mut row, mut heard) = match session.streamed(index) {
        Some(streamed) => {
            let render = streamed.render;
            let at = streamed.start + session.position.clamp(0.0, streamed.length());
            let open = render.open_from(at).max(streamed.cue);
            // Its rows up to there, as the queue holds them.
            let open = (streamed.cue..=open)
                .take_while(|&cue| {
                    let row = index + cue - streamed.cue;
                    queue.get(row).zip(render.cues.get(cue)).is_some_and(|(track, cue)| track.id == cue.track_id)
                })
                .last()
                .unwrap_or(streamed.cue);
            (render.plan().first(open + 1), index + open - streamed.cue, Some(open))
        }
        None => {
            if index + 1 >= queue.len() {
                return layout;
            }
            layout.cuts.push((queue[index].id, CutWhy::Playing));
            (single(queue[index + 1].id), index + 1, None)
        }
    };
    // The row planned as far as, or the last one held by hand, whichever is
    // further, laid out to its end however far ahead.
    let planned = session.plan_until.and_then(|track| queue.iter().skip(index).position(|queued| queued.id == track)).map(|at| index + at);
    let held = (index..queue.len()).rev().find(|&row| session.held_by_hand(row));
    let planned = planned.max(held);
    // Seconds from now until the row `row` ends and the next comes in.
    let mut ahead = (length(index) - session.position).max(0.0) + (index + 1..=row).map(length).sum::<f64>();

    let close = |layout: &mut Layout, run: MixPlan, heard: &mut Option<usize>| {
        if run.tracks.len() >= 2 {
            if let Some(open) = heard.take() {
                layout.heard = Some((layout.runs.len(), open));
            }
            layout.runs.push(run);
        }
        *heard = None;
    };
    while row + 1 < queue.len() {
        let own = own_way(session, row);
        let (from, next) = (queue[row].id, queue[row + 1].id);
        let pick = session.picks.iter().find(|pick| pick.from == from && pick.to == next);
        let past = ahead > HORIZON && planned.is_none_or(|planned| row > planned);
        if past && own.is_none() {
            // Past the horizon only a mix segment's own stretch goes on.
            break;
        }
        let joined = match pick {
            Some(pick) if pick.way.is_none() => Err(CutWhy::Picked),
            _ => {
                // A run has room for a pick, as for any way, but inside a
                // mix segment's own stretch.
                let room = own.is_some() || run.tracks.len() < RUN_UP_TO;
                let picked = pick.and_then(|pick| pick.way.as_ref()).map(|picked| match room {
                    true => way(&run, next, Some(picked), true),
                    false => Err(CutWhy::RunFull),
                });
                if picked.as_ref().is_some_and(Result::is_err) {
                    layout.unfit.push(from);
                }
                match picked {
                    Some(Ok(found)) => Ok(found),
                    _ if room => way(&run, next, own, false),
                    _ => Err(CutWhy::RunFull),
                }
            }
        };
        match joined {
            Ok(found) => {
                run.tracks.push(next);
                run.ways.push(found);
            }
            Err(why) => {
                if past {
                    if why == CutWhy::Picked {
                        layout.cuts.push((from, why));
                    }
                    break;
                }
                close(&mut layout, std::mem::replace(&mut run, single(next)), &mut heard);
                layout.cuts.push((from, why));
            }
        }
        row += 1;
        if !past {
            ahead += length(row);
        }
    }
    close(&mut layout, run, &mut heard);
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixCue;
    use crate::catalogue::RemoteTrack;
    use crate::session::{Group, MixSegment, Op, Pick};

    fn scored(score: f64, ratio: f64, key_steps: Option<u32>) -> MixWay {
        MixWay { score, ratio, key_steps, ..Default::default() }
    }

    #[test]
    fn levels_follow_the_thresholds() {
        let at = |score| level(Some(&scored(score, 1.0, Some(0))), None);
        assert_eq!(at(0.5), Level::Smooth);
        assert_eq!(at(0.49), Level::Ok);
        assert_eq!(at(0.35), Level::Ok);
        assert_eq!(at(0.34), Level::Risky);
        assert_eq!(level(Some(&scored(0.9, 1.0, None)), Some(CutWhy::Tempo)), Level::Risky);
        assert_eq!((level_of_score(0.5), level_of_score(0.35), level_of_score(0.34)), (Level::Smooth, Level::Ok, Level::Risky));
        assert_eq!(level(None, Some(CutWhy::RenderFailed)), Level::Risky);
    }

    /// The real case: a great way in and a way out scoring risky made one
    /// "ok" score, then a risky transition on the timeline once placed.
    #[test]
    fn a_bridge_is_rated_by_its_weaker_way_as_the_timeline_rates_each() {
        let bridge = |into: Option<f64>, out: Option<f64>| MixBridge {
            track_id: 9,
            into: into.map(|score| scored(score, 1.0, Some(0))),
            out: out.map(|score| scored(score, 1.0 / 0.947, Some(2))),
            score: 0.0,
        };
        assert_eq!(bridge_level(&bridge(Some(0.6), Some(0.25)), true, true), Level::Risky);
        assert_eq!(bridge_level(&bridge(Some(0.6), Some(0.4)), true, true), Level::Ok);
        assert_eq!(bridge_level(&bridge(Some(0.6), Some(0.55)), true, true), Level::Smooth);
        assert_eq!(bridge_level(&bridge(Some(0.4), None), true, false), Level::Ok, "one side only, at an end");
        assert_eq!(bridge_level(&bridge(None, Some(0.55)), false, true), Level::Smooth, "at the start");
        assert_eq!(bridge_level(&bridge(None, None), false, false), Level::Risky, "no way at all is a cut");
        let way = bridge(Some(0.6), Some(0.25)).out.unwrap();
        assert_eq!(bridge_level(&bridge(Some(0.6), Some(0.25)), true, true), level(Some(&way), None));
    }

    /// A track with a neighbour it does not mix with is cut there, which
    /// the timeline rates risky, however well its other way goes.
    #[test]
    fn a_bridge_missing_a_way_to_a_neighbour_is_risky() {
        let bridge = |into: Option<f64>, out: Option<f64>| MixBridge {
            track_id: 9,
            into: into.map(|score| scored(score, 1.0, Some(0))),
            out: out.map(|score| scored(score, 1.0, Some(0))),
            score: 0.0,
        };
        assert_eq!(bridge_level(&bridge(None, Some(0.6)), true, true), Level::Risky, "no way in from the track before");
        assert_eq!(bridge_level(&bridge(Some(0.6), None), true, true), Level::Risky, "no way out into the track after");
        assert_eq!(bridge_level(&bridge(Some(0.6), None), false, true), Level::Risky);
        assert_eq!(bridge_level(&bridge(Some(0.6), None), true, false), Level::Smooth);
    }

    #[test]
    fn level_why_names_a_key_clash_and_a_tempo_jump() {
        assert_eq!(level_why(Some(&scored(0.8, 1.0, Some(0))), None), None, "smooth needs no why");
        assert_eq!(level_why(Some(&scored(0.4, 1.0, Some(3))), None), Some("key clash".into()));
        assert_eq!(level_why(Some(&scored(0.4, 1.0, Some(2))), None), None);
        assert_eq!(level_why(Some(&scored(0.4, 1.0 / 0.94, Some(1))), None), Some("tempo \u{2212}6%".into()));
        assert_eq!(level_why(Some(&scored(0.4, 1.0 / 1.05, Some(1))), None), Some("tempo +5%".into()));
        assert_eq!(level_why(None, Some(CutWhy::RunFull)), Some("run too long".into()));
        // Risky with nothing else to blame: the blend itself.
        assert_eq!(level_why(Some(&scored(0.2, 1.0, Some(1))), None), Some("weak blend".into()));
        assert_eq!(level_why(Some(&scored(0.2, 1.0, Some(4))), None), Some("key clash".into()));
    }

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("track {id}"), duration: Some(100), streamable: true, ..Default::default() }
    }

    fn queued(ids: &[i64], index: usize) -> Session {
        let mut session = Session::default();
        let op = Op::Load { tracks: ids.iter().copied().map(track).collect(), index, group: None, what: None, on: false };
        session.apply(op, 0, 1).unwrap();
        session
    }

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ..MixWay::default() }
    }

    /// Ways only between the pairs listed, a mix segment's own taken as
    /// they are; every ask written down.
    /// A way picked that scores below nothing stands for one that no
    /// longer fits; two not listed are out of each other's tempo.
    fn ways<'a>(pairs: &[(i64, i64)], asked: &'a mut Vec<(i64, i64, bool)>) -> impl FnMut(&MixPlan, i64, Option<&MixWay>, bool) -> Result<MixWay, CutWhy> + 'a {
        let pairs = pairs.to_vec();
        move |run, next, own, picked| {
            let last = *run.tracks.last().unwrap();
            asked.push((last, next, own.is_some()));
            match own {
                Some(own) if picked && own.score < 0.0 => Err(CutWhy::PickDoesNotFit),
                Some(own) => Ok(own.clone()),
                None if pairs.contains(&(last, next)) => Ok(way(next, 0.5)),
                None => Err(CutWhy::Tempo),
            }
        }
    }

    fn picked(mut session: Session, picks: &[(i64, i64, Option<MixWay>)]) -> Session {
        session.picks = picks.iter().map(|(from, to, way)| Pick { from: *from, to: *to, way: way.clone() }).collect();
        session
    }

    fn cut(layout: &Layout) -> Vec<i64> {
        layout.cuts.iter().map(|(track, _)| *track).collect()
    }

    fn tracks(layout: &Layout) -> Vec<Vec<i64>> {
        layout.runs.iter().map(|run| run.tracks.clone()).collect()
    }

    #[test]
    fn neighbours_that_mix_make_runs_and_the_rest_are_cut() {
        // Tracks of 100 seconds, the first playing plainly at its start: it
        // stays plain and is cut out of, and the first run starts after it.
        let session = queued(&[1, 2, 3, 4, 5, 6, 7], 0);
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(1, 2), (2, 3), (3, 4), (5, 6), (6, 7)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4], vec![5, 6, 7]]);
        assert_eq!(layout.cuts, vec![(1, CutWhy::Playing), (4, CutWhy::Tempo)]);
        assert_eq!(layout.runs[0].ways.iter().map(|way| way.to).collect::<Vec<_>>(), vec![3, 4]);
        assert_eq!(layout.heard, None);
        assert!(!asked.iter().any(|ask| ask.0 == 1), "what is playing plainly is not asked about");
    }

    #[test]
    fn only_the_next_ten_minutes_are_looked_at() {
        let session = queued(&(1..=20).collect::<Vec<_>>(), 0);
        let mut asked = Vec::new();
        let every: Vec<(i64, i64)> = (1..20).map(|k| (k, k + 1)).collect();
        let layout = lay_out(&session, ways(&every, &mut asked));
        // 100 seconds left of the first: the join into track k comes in
        // (k - 1) × 100 seconds from now, and those up to ten minutes are
        // looked at.
        assert_eq!(tracks(&layout), vec![(2..=7).collect::<Vec<_>>()]);
        assert_eq!(asked.len(), 5);
    }

    #[test]
    fn lay_out_reaches_the_planned_track_past_the_horizon() {
        let mut session = queued(&(1..=20).collect::<Vec<_>>(), 0);
        let every: Vec<(i64, i64)> = (1..20).map(|k| (k, k + 1)).collect();
        // Planned as far as track 12: laid out to its end, the join out of
        // it into 13 too, and no further.
        session.plan_until = Some(12);
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=13).collect::<Vec<_>>()]);
        // Planned nearer than the horizon, the horizon still holds.
        session.plan_until = Some(4);
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=7).collect::<Vec<_>>()]);
    }

    #[test]
    fn lay_out_reaches_the_furthest_locked_track() {
        let mut session = queued(&(1..=20).collect::<Vec<_>>(), 0);
        let every: Vec<(i64, i64)> = (1..20).map(|k| (k, k + 1)).collect();
        // Locked, pinned or picked, as far as track 12: laid out to its end.
        session.locked = vec![12];
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=13).collect::<Vec<_>>()]);
        session.locked.clear();
        session.pins = vec![12];
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=13).collect::<Vec<_>>()]);
        // The furthest of the plan and the lock wins, either way round.
        session.pins.clear();
        session.locked = vec![9];
        session.plan_until = Some(11);
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=12).collect::<Vec<_>>()]);
        session.plan_until = Some(5);
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=10).collect::<Vec<_>>()]);
        // A lock behind the current row counts for nothing.
        session.locked = vec![1];
        session.plan_until = None;
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![(2..=7).collect::<Vec<_>>()]);
    }

    #[test]
    fn a_run_grows_no_longer_than_its_cap() {
        let mut session = queued(&(1..=80).collect::<Vec<_>>(), 0);
        for track in &mut session.queue {
            track.duration = Some(1);
        }
        let every: Vec<(i64, i64)> = (1..80).map(|k| (k, k + 1)).collect();
        let layout = lay_out(&session, ways(&every, &mut Vec::new()));
        assert_eq!(layout.runs[0].tracks.len(), RUN_UP_TO);
        assert_eq!(layout.runs[1].tracks[0], 2 + RUN_UP_TO as i64);
        assert!(layout.cuts.contains(&(1 + RUN_UP_TO as i64, CutWhy::RunFull)));
    }

    fn cue(track_id: i64, enters: f64, transition: Option<(f64, f64)>) -> MixCue {
        MixCue { own: None, track_id, enters, leaves: transition.map_or(400.0, |(_, end)| end), transition, swap: transition.map(|(a, b)| (a + b) / 2.0) }
    }

    /// A rendered run or mix of 2, 3 and 4, each 100 seconds in and mixing
    /// out over its last 30.
    fn rendered(key: &str) -> MixSegment {
        MixSegment {
            key: key.into(),
            seconds: 300.0,
            cues: vec![cue(2, 0.0, Some((70.0, 100.0))), cue(3, 70.0, Some((170.0, 200.0))), cue(4, 170.0, None)],
            ways: vec![way(3, 0.9), way(4, 0.9)],
            ..MixSegment::default()
        }
    }

    #[test]
    fn what_is_heard_stays_as_it_is_up_to_its_open_way_out() {
        let mut session = queued(&[1, 2, 3, 4, 5, 6], 2);
        session.apply(Op::Mixed { on: true }, 0, 1).unwrap();
        session.apply(Op::Mixing { runs: vec![rendered("old")], cuts: vec![1], why: Vec::new(), unfit: Vec::new() }, 0, 1).unwrap();
        assert_eq!(session.streamed(2).map(|streamed| streamed.cue), Some(1));

        // Early in 3's part: 3's way out may still change, so the old run is
        // kept to 3 and the rest asked again.
        session.position = 5.0;
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(3, 4), (4, 5)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4, 5]]);
        assert_eq!(layout.runs[0].ways[0], way(3, 0.9), "the way into 3 is the old one's");
        assert_eq!(layout.runs[0].ways[1], way(4, 0.5), "3's way out asked again");
        assert_eq!(layout.heard, Some((0, 1)));
        assert_eq!(asked.first(), Some(&(3, 4, false)));

        // Mixing out into 4 already: kept to 4, with the way it is heard by.
        session.position = 90.0;
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(4, 5)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4, 5]]);
        assert_eq!(layout.runs[0].ways[1], way(4, 0.9));
        assert_eq!(layout.heard, Some((0, 2)));
        assert_eq!(asked.first(), Some(&(4, 5, false)));
    }

    #[test]
    fn a_mix_segments_own_ways_are_taken_and_joins_around_it_asked() {
        let mut session = queued(&[1], 0);
        let mix = rendered("mix");
        let op = Op::Append { tracks: [2, 3, 4].map(track).to_vec(), group: Some(GroupKind::Mix(mix.clone())) };
        session.apply(op, session.queue_version, 1).unwrap();
        session.apply(Op::Append { tracks: vec![track(5)], group: None }, session.queue_version, 1).unwrap();
        // Track 1 plays plainly; 1 into 2 is not asked, the segment's own
        // ways are taken, and its end is joined on to 5.
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(4, 5)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4, 5]]);
        assert_eq!(&layout.runs[0].ways[..2], &mix.ways[..]);
        assert_eq!(asked, vec![(2, 3, true), (3, 4, true), (4, 5, false)]);

        // A segment's own stretch goes on past the horizon.
        let mut long = session.clone();
        long.queue[0].duration = Some(900);
        // Not held by hand: the 5 the device appended is locked, and would be reached.
        long.locked.clear();
        let layout = lay_out(&long, ways(&[(4, 5)], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4]], "its own, and nothing past the horizon");
        assert_eq!(cut(&layout), vec![1]);
    }

    #[test]
    fn a_group_of_another_kind_has_no_ways_of_its_own() {
        let mut session = queued(&[1, 2, 3], 0);
        session.groups = vec![Group { id: 9, kind: GroupKind::Added, tracks: vec![1, 2, 3], continued: false }];
        assert_eq!(own_way(&session, 1), None);
    }

    #[test]
    fn a_pick_is_laid_out_in_place_of_the_servers_way() {
        let session = picked(queued(&[1, 2, 3, 4, 5], 0), &[(3, 4, Some(way(4, 0.8)))]);
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(2, 3), (3, 4)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4]]);
        assert_eq!(layout.runs[0].ways, vec![way(3, 0.5), way(4, 0.8)]);
        assert!(asked.contains(&(3, 4, true)), "the pick is asked about as the run's own");
        assert!(layout.unfit.is_empty());
    }

    #[test]
    fn a_cut_pick_ends_the_run_there() {
        let session = picked(queued(&[1, 2, 3, 4, 5], 0), &[(3, 4, None)]);
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(2, 3), (3, 4), (4, 5)], &mut asked));
        assert_eq!(tracks(&layout), vec![vec![2, 3], vec![4, 5]]);
        assert_eq!(layout.cuts, vec![(1, CutWhy::Playing), (3, CutWhy::Picked)]);
        assert!(!asked.iter().any(|ask| (ask.0, ask.1) == (3, 4)), "a cut picked is not asked about");
    }

    #[test]
    fn a_pick_that_no_longer_fits_is_set_aside_not_cut() {
        // The server says the way picked no longer fits: the run goes on by
        // its own best, and the pick is kept but marked.
        let session = picked(queued(&[1, 2, 3, 4, 5], 0), &[(3, 4, Some(way(4, -1.0)))]);
        let layout = lay_out(&session, ways(&[(2, 3), (3, 4)], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4]]);
        assert_eq!(layout.runs[0].ways[1], way(4, 0.5));
        assert_eq!(layout.unfit, vec![3]);
        assert_eq!(session.picks.len(), 1);

        // Where the server has no way either, it is cut, for the server's
        // reason.
        let layout = lay_out(&session, ways(&[(2, 3)], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3]]);
        assert_eq!(layout.cuts, vec![(1, CutWhy::Playing), (3, CutWhy::Tempo), (4, CutWhy::Tempo)]);
        assert_eq!(layout.unfit, vec![3]);
    }

    #[test]
    fn a_pick_between_tracks_no_longer_neighbours_is_ignored() {
        let plain = queued(&[1, 2, 3, 4, 5], 0);
        let session = picked(plain.clone(), &[(2, 4, Some(way(4, 0.8))), (4, 2, None)]);
        let mut asked = Vec::new();
        let layout = lay_out(&session, ways(&[(2, 3), (3, 4)], &mut asked));
        assert_eq!(layout, lay_out(&plain, ways(&[(2, 3), (3, 4)], &mut Vec::new())));
        assert!(asked.iter().all(|ask| !ask.2), "no way given");
        assert!(layout.unfit.is_empty());
    }

    #[test]
    fn a_pick_wins_over_a_segments_own_way() {
        let mut session = queued(&[1], 0);
        let mix = rendered("mix");
        let op = Op::Append { tracks: [2, 3, 4].map(track).to_vec(), group: Some(GroupKind::Mix(mix.clone())) };
        session.apply(op, session.queue_version, 1).unwrap();
        session.apply(Op::Append { tracks: vec![track(5)], group: None }, session.queue_version, 1).unwrap();

        let chosen = picked(session.clone(), &[(2, 3, Some(way(3, 0.1)))]);
        let layout = lay_out(&chosen, ways(&[(4, 5)], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4, 5]]);
        assert_eq!(layout.runs[0].ways[..2], [way(3, 0.1), way(4, 0.9)]);

        // A pick that does not fit falls back on the segment's own.
        let unfit = picked(session.clone(), &[(2, 3, Some(way(3, -1.0)))]);
        let layout = lay_out(&unfit, ways(&[(4, 5)], &mut Vec::new()));
        assert_eq!(layout.runs[0].ways[..2], mix.ways[..]);
        assert_eq!(layout.unfit, vec![2]);

        // A cut picked inside the segment's own stretch ends the run there.
        let cut = picked(session, &[(3, 4, None)]);
        let layout = lay_out(&cut, ways(&[(4, 5)], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3], vec![4, 5]]);
        assert_eq!(layout.cuts, vec![(1, CutWhy::Playing), (3, CutWhy::Picked)]);
    }

    #[test]
    fn cuts_say_why() {
        let session = queued(&[1, 2, 3, 4, 5, 6], 0);
        let layout = lay_out(&session, |run, next, _, _| {
            let last = *run.tracks.last().unwrap();
            match (last, next) {
                (2, 3) | (5, 6) => Ok(way(next, 0.5)),
                (_, 4) => Err(CutWhy::NotAnalysed(4)),
                _ => Err(CutWhy::Tempo),
            }
        });
        assert_eq!(tracks(&layout), vec![vec![2, 3], vec![5, 6]]);
        assert_eq!(layout.cuts, vec![(1, CutWhy::Playing), (3, CutWhy::NotAnalysed(4)), (4, CutWhy::Tempo)]);
    }

    #[test]
    fn why_reads_as_a_word_and_one_unknown_reads_as_unknown() {
        let why = vec![
            (1, CutWhy::NotAnalysed(12)),
            (2, CutWhy::Tempo),
            (3, CutWhy::PickDoesNotFit),
            (4, CutWhy::RunFull),
            (5, CutWhy::Playing),
            (6, CutWhy::RenderFailed),
        ];
        let json = serde_json::to_string(&why).unwrap();
        assert_eq!(json, r#"[[1,{"not-analysed":12}],[2,"tempo"],[3,"pick-does-not-fit"],[4,"run-full"],[5,"playing"],[6,"render-failed"]]"#);
        assert_eq!(serde_json::from_str::<Vec<(i64, CutWhy)>>(&json).unwrap(), why);
        let newer: Vec<(i64, CutWhy)> = serde_json::from_str(r#"[[1,"by-ear"],[2,{"too-far":3}],[3,"no-phrases"]]"#).unwrap();
        assert_eq!(newer, vec![(1, CutWhy::Unknown), (2, CutWhy::Unknown), (3, CutWhy::NoPhrases)]);
    }

    #[test]
    fn a_pick_alike_a_segments_own_way_that_does_not_fit_falls_back_on_it() {
        // The listener picked the very way the segment has, and it does not
        // fit as a pick: the segment's own is still taken, as its own.
        let mut session = queued(&[1], 0);
        let mut mix = rendered("mix");
        mix.ways[0].score = -1.0;
        let op = Op::Append { tracks: [2, 3, 4].map(track).to_vec(), group: Some(GroupKind::Mix(mix.clone())) };
        session.apply(op, session.queue_version, 1).unwrap();
        let session = picked(session, &[(2, 3, Some(mix.ways[0].clone()))]);
        let layout = lay_out(&session, ways(&[], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![vec![2, 3, 4]]);
        assert_eq!(layout.runs[0].ways, mix.ways);
        assert_eq!(layout.unfit, vec![2]);
    }

    #[test]
    fn a_pick_inside_a_segments_own_stretch_is_taken_past_the_runs_cap() {
        let count = RUN_UP_TO + 2;
        let ids: Vec<i64> = (2..2 + count as i64).collect();
        let mix = MixSegment {
            key: "long".into(),
            seconds: count as f64,
            cues: ids.iter().enumerate().map(|(k, &id)| cue(id, k as f64, (k + 1 < count).then_some((k as f64 + 0.5, k as f64 + 1.0)))).collect(),
            ways: ids[1..].iter().map(|&id| way(id, 0.9)).collect(),
            ..MixSegment::default()
        };
        let mut session = queued(&[1], 0);
        session.apply(Op::Append { tracks: ids.iter().copied().map(track).collect(), group: Some(GroupKind::Mix(mix)) }, session.queue_version, 1).unwrap();
        for track in &mut session.queue {
            track.duration = Some(1);
        }
        let (from, to) = (ids[count - 2], ids[count - 1]);
        let session = picked(session, &[(from, to, Some(way(to, 0.2)))]);
        let layout = lay_out(&session, ways(&[], &mut Vec::new()));
        assert_eq!(tracks(&layout), vec![ids.clone()]);
        assert_eq!(layout.runs[0].ways.last(), Some(&way(to, 0.2)));
        assert!(layout.unfit.is_empty());

        // Outside a segment, a run full has no room for a pick.
        let mut plain = queued(&(1..=count as i64 + 1).collect::<Vec<_>>(), 0);
        for track in &mut plain.queue {
            track.duration = Some(1);
        }
        let every: Vec<(i64, i64)> = (1..=count as i64).map(|k| (k, k + 1)).collect();
        let full = 1 + RUN_UP_TO as i64;
        let plain = picked(plain, &[(full, full + 1, Some(way(full + 1, 0.2)))]);
        let mut asked = Vec::new();
        let layout = lay_out(&plain, ways(&every, &mut asked));
        assert!(layout.cuts.contains(&(full, CutWhy::RunFull)));
        assert_eq!(layout.unfit, vec![full]);
        assert!(!asked.contains(&(full, full + 1, true)), "not asked about");
    }
}
