//! Listening to a set before the night: where a second of the set plays in
//! its runs' streams and back, the stretches *transitions only* plays, and
//! whether a run can play yet. Pure, so the app's player only drives it.
//!
//! A run plays its render's stream when it has one, a one-track run plays
//! its track's own file, and a run not rendered yet waits for its render.
//! Runs play back to back, each to its own stream's end, so at a seam the
//! run's last track plays whole in a stretch the set's clock shows shorter:
//! the playhead runs faster there.

use crate::api::SetRun;

/// Seconds played before a transition's start, in *transitions only*.
pub const LEAD: f64 = 8.0;
/// Seconds played after a transition's end, in *transitions only*.
pub const TAIL: f64 = 8.0;
/// Seconds a render must reach past the playhead before it plays.
pub const READY_AHEAD: f64 = 15.0;

/// A place in a set: a run, and a second of that run's stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub run: usize,
    pub at: f64,
}

/// Where each row of a rendered run starts, as (set second, stream second),
/// followed by the run's end, (`to`, the stream's length). A row's stream
/// span starts at the middle of the transition into it, the first at 0; a
/// row the one before hands over to with no transition, cut straight in,
/// starts where its cue says it enters. `None` for a run read by the set's
/// clock: no render, a render that plays for no time, a render whose tracks
/// don't match the run's, or one track.
fn anchors(run: &SetRun) -> Option<Vec<(f64, f64)>> {
    let render = run.render.as_ref().filter(|render| render.seconds > 0.0)?;
    let rows = run.tracks.len();
    if rows < 2 || render.tracks.len() != rows || run.starts.len() != rows {
        return None;
    }
    let mut anchors = Vec::with_capacity(rows + 1);
    anchors.push((run.from, 0.0));
    for row in 1..rows {
        let into = &render.tracks[row - 1];
        let at = into.transition.map_or(render.tracks[row].enters, |(start, end)| (start + end) / 2.0);
        anchors.push((run.starts[row], at));
    }
    anchors.push((run.to, render.seconds));
    Some(anchors)
}

/// The anchors' row holding `value`, read by `side` (0 the set's, 1 the
/// stream's): the last whose start is at or before it, the first if none.
fn row_of(anchors: &[(f64, f64)], value: f64, side: fn(&(f64, f64)) -> f64) -> usize {
    let rows = anchors.len() - 1;
    (0..rows).rev().find(|&row| side(&anchors[row]) <= value).unwrap_or(0)
}

/// Where `value` lies from `from` to `to`, carried onto `onto_from` to
/// `onto_to`; a span of nothing gives its start.
fn carry(value: f64, (from, to): (f64, f64), (onto_from, onto_to): (f64, f64)) -> f64 {
    if to > from {
        onto_from + (value - from) / (to - from) * (onto_to - onto_from)
    } else {
        onto_from
    }
}

/// Where a second of the set plays: the run that covers it and the second
/// of that run's stream. Before the set's start is its start; at or past
/// the last run's end is the end, `None`.
pub fn place_at(runs: &[SetRun], second: f64) -> Option<Place> {
    let run = runs.iter().position(|run| second < run.to)?;
    let second = second.max(runs[run].from);
    let at = match anchors(&runs[run]) {
        Some(anchors) => {
            let row = row_of(&anchors, second, |anchor| anchor.0);
            let (start, end) = (anchors[row], anchors[row + 1]);
            carry(second, (start.0, end.0), (start.1, end.1))
        }
        None => second - runs[run].from,
    };
    Some(Place { run, at })
}

/// The set's second a second of a run's stream plays at, never outside the
/// run: the inverse of `place_at`.
pub fn second_at(run: &SetRun, at: f64) -> f64 {
    let second = match anchors(run) {
        Some(anchors) => {
            let at = at.clamp(0.0, anchors[anchors.len() - 1].1);
            let row = row_of(&anchors, at, |anchor| anchor.1);
            let (start, end) = (anchors[row], anchors[row + 1]);
            carry(at, (start.1, end.1), (start.0, end.0))
        }
        None => run.from + at,
    };
    second.clamp(run.from, run.to.max(run.from))
}

/// How long a run's stream plays: its render's length when it has one,
/// else its stretch of the set's clock. A one-track run plays its track's
/// own file, whose real end may lie past `to`: this still says `to - from`,
/// so *transitions only*'s last `LEAD` seconds before a seam end there.
pub fn stream_seconds(run: &SetRun) -> f64 {
    match &run.render {
        Some(render) if render.seconds > 0.0 => render.seconds,
        _ => run.to - run.from,
    }
}

/// The track a second of a run's stream plays: its row whose stream span
/// holds it, by the same anchors as `place_at`.
pub fn track_at(run: &SetRun, at: f64) -> Option<i64> {
    let row = match anchors(run) {
        Some(anchors) => row_of(&anchors, at, |anchor| anchor.1),
        None => {
            let second = run.from + at;
            run.starts.iter().rposition(|&start| start <= second).unwrap_or(0)
        }
    };
    run.tracks.get(row).copied()
}

/// What *transitions only* plays of a stretch.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Seconds `start` to `end` of a run's stream, which waits for its
    /// render where there is none yet.
    Stream { run: usize, start: f64, end: f64 },
    /// A way inside a run not rendered: the two-track rehearsal of it.
    Rehearse { from: i64, to: i64 },
}

/// One stretch *transitions only* plays: into which track, from which
/// second of the set, and what of it plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub into: i64,
    pub second: f64,
    pub piece: Piece,
}

/// The stretches *transitions only* plays, in the set's order: each way
/// inside a rendered run, `LEAD` seconds before it to `TAIL` after; each
/// way inside a run not rendered as its rehearsal; and each join between
/// two runs, a cut or a seam, as the last `LEAD` seconds of the one then
/// the first `TAIL` of the next, no longer than the next plays. A way of a
/// rendered run whose cue has no transition, a cut straight in, has no
/// stretch: there is nothing to hear but the cut.
pub fn stretches(runs: &[SetRun]) -> Vec<Stretch> {
    let mut stretches = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        match (anchors(run), &run.render) {
            (Some(_), Some(render)) => {
                for (row, cue) in render.tracks.iter().enumerate() {
                    let (Some((start, end)), Some(&into)) = (cue.transition, run.tracks.get(row + 1)) else { continue };
                    stretches.push(Stretch {
                        into,
                        second: second_at(run, start),
                        piece: Piece::Stream { run: index, start: (start - LEAD).max(0.0), end: (end + TAIL).min(render.seconds) },
                    });
                }
            }
            _ => {
                for row in 1..run.tracks.len() {
                    stretches.push(Stretch {
                        into: run.tracks[row],
                        second: run.starts.get(row).copied().unwrap_or(run.from),
                        piece: Piece::Rehearse { from: run.tracks[row - 1], to: run.tracks[row] },
                    });
                }
            }
        }
        let Some(next) = runs.get(index + 1) else { continue };
        let Some(&into) = next.tracks.first() else { continue };
        let seconds = stream_seconds(run);
        stretches.push(Stretch {
            into,
            second: next.from,
            piece: Piece::Stream { run: index, start: (seconds - LEAD).max(0.0), end: seconds },
        });
        let tail = TAIL.min(stream_seconds(next)).max(0.0);
        stretches.push(Stretch { into, second: next.from, piece: Piece::Stream { run: index + 1, start: 0.0, end: tail } });
    }
    stretches
}

/// The stretch nearest a second of the set, the earlier of two as near.
pub fn stretch_at(stretches: &[Stretch], second: f64) -> Option<usize> {
    let mut nearest: Option<(usize, f64)> = None;
    for (index, stretch) in stretches.iter().enumerate() {
        let off = (stretch.second - second).abs();
        if nearest.is_none_or(|(_, best)| off < best) {
            nearest = Some((index, off));
        }
    }
    nearest.map(|(index, _)| index)
}

/// Whether a run can play its stream from `_start` up to `end` now. A
/// one-track run plays its file as it is. A render is ready once done, or
/// once `rendered` reaches `end`, or its own end: `rendered` is how far it
/// is written on from the playhead when it was asked with one (the
/// renderer's `written_from`), else from its top, so the start needs
/// nothing more than the end does. A render that plays for no time is not
/// ready until done.
pub fn ready(run: &SetRun, _start: f64, end: f64) -> bool {
    if run.tracks.len() == 1 {
        return true;
    }
    match &run.render {
        Some(render) if render.done => true,
        Some(render) => render.seconds > 0.0 && render.rendered >= end.min(render.seconds),
        None => false,
    }
}

/// Why a run can't play at a second of its stream, and the track that is
/// why: the one its reason names, else the one playing there or its first.
/// The keeper's refusal stops all of it; a render that failed part way
/// still plays what it rendered.
pub fn cant_play(run: &SetRun, at: f64) -> Option<(i64, String)> {
    if let Some(why) = &run.failed {
        let track = track_named(why).or(run.tracks.first().copied())?;
        return Some((track, why.clone()));
    }
    let render = run.render.as_ref()?;
    let why = render.failed.as_ref().filter(|_| render.rendered <= at)?;
    let track = track_named(why).or_else(|| track_at(run, at))?;
    Some((track, why.clone()))
}

/// The track a reason names: the number after "track ", the first that
/// reads as one.
pub fn track_named(why: &str) -> Option<i64> {
    why.match_indices("track ").find_map(|(index, word)| {
        let after = &why[index + word.len()..];
        let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
        after[..digits].parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{MixCue, MixRender};

    fn cue(track_id: i64, transition: Option<(f64, f64)>) -> MixCue {
        MixCue { track_id, enters: 0.0, leaves: 0.0, transition, swap: None, own: None }
    }
    fn rendered(seconds: f64, tracks: Vec<MixCue>, rendered: f64, done: bool) -> MixRender {
        MixRender { key: "k".into(), stream: "/api/mix/render/k/stream/s".into(), seconds, rendered, done, failed: None, tracks }
    }
    fn runs() -> Vec<SetRun> {
        vec![
            SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0, key: Some("k".into()),
                     render: Some(rendered(500.0, vec![cue(1, Some((190.0, 210.0))), cue(2, None)], 500.0, true)), failed: None },
            SetRun { tracks: vec![3], starts: vec![400.0], from: 400.0, to: 640.0, ..SetRun::default() },
            SetRun { tracks: vec![4, 5], starts: vec![640.0, 820.0], from: 640.0, to: 1000.0, key: Some("c".into()), ..SetRun::default() },
        ]
    }

    #[test]
    fn a_second_of_the_set_is_a_place_in_a_runs_stream() {
        let runs = runs();
        assert_eq!(place_at(&runs, 100.0), Some(Place { run: 0, at: 100.0 }));
        assert_eq!(place_at(&runs, 300.0), Some(Place { run: 0, at: 350.0 }), "the run's last track plays whole: 200 s of the set are 300 of its stream");
        assert_eq!(second_at(&runs[0], 350.0), 300.0);
        assert_eq!(second_at(&runs[0], 9_999.0), 400.0, "never past its run");
        assert_eq!(place_at(&runs, 450.0), Some(Place { run: 1, at: 50.0 }), "one track: its own seconds");
        assert_eq!(place_at(&runs, 700.0), Some(Place { run: 2, at: 60.0 }), "not rendered: by the set's clock");
        assert_eq!(place_at(&runs, -5.0), Some(Place { run: 0, at: 0.0 }));
        assert_eq!(place_at(&runs, 1000.0), None, "past the end");
        assert_eq!(place_at(&[], 0.0), None, "a set with no runs");
        assert_eq!(track_at(&runs[0], 350.0), Some(2));
    }

    #[test]
    fn transitions_only_plays_each_way_and_each_join_between_runs() {
        let got = stretches(&runs());
        assert_eq!(got, vec![
            Stretch { into: 2, second: 190.0, piece: Piece::Stream { run: 0, start: 182.0, end: 218.0 } },
            Stretch { into: 3, second: 400.0, piece: Piece::Stream { run: 0, start: 492.0, end: 500.0 } },
            Stretch { into: 3, second: 400.0, piece: Piece::Stream { run: 1, start: 0.0, end: 8.0 } },
            Stretch { into: 4, second: 640.0, piece: Piece::Stream { run: 1, start: 232.0, end: 240.0 } },
            Stretch { into: 4, second: 640.0, piece: Piece::Stream { run: 2, start: 0.0, end: 8.0 } },
            Stretch { into: 5, second: 820.0, piece: Piece::Rehearse { from: 4, to: 5 } },
        ]);
        assert_eq!(stretch_at(&got, 600.0), Some(3), "the nearest, the earlier of a join's two");
        assert_eq!(stretch_at(&got, 0.0), Some(0));
        assert_eq!(stretch_at(&[], 10.0), None);
    }

    #[test]
    fn a_run_is_ready_where_its_render_reaches() {
        let runs = runs();
        assert!(ready(&runs[0], 0.0, 15.0));
        assert!(ready(&runs[1], 0.0, 15.0), "one track plays as it is");
        assert!(!ready(&runs[2], 0.0, 15.0), "no render yet");
        let going = SetRun { render: Some(rendered(360.0, vec![], 100.0, false)), ..runs[2].clone() };
        assert!(ready(&going, 80.0, 95.0));
        assert!(!ready(&going, 90.0, 105.0));
        let near_end = SetRun { render: Some(rendered(360.0, vec![], 360.0, false)), ..runs[2].clone() };
        assert!(ready(&near_end, 350.0, 365.0), "its end is as far as there is");
    }

    #[test]
    fn the_edges_of_the_clock_are_their_runs() {
        let runs = runs();
        assert_eq!(second_at(&runs[0], -20.0), 0.0, "before its stream: its start");
        assert_eq!(second_at(&runs[1], -20.0), 400.0, "one track, before its file: its start");
        assert_eq!(place_at(&runs, 400.0), Some(Place { run: 1, at: 0.0 }), "a run's end is the next one's start");
        assert_eq!(place_at(&runs, 399.999).map(|place| place.run), Some(0));
        assert_eq!(second_at(&runs[1], 50.0), 450.0, "one track: its own seconds");
        assert_eq!(second_at(&runs[2], 60.0), 700.0, "not rendered: the set's clock");
        assert_eq!(second_at(&runs[2], 9_999.0), 1000.0, "never past its run");
    }

    #[test]
    fn a_rendered_rows_place_is_the_middle_of_the_way_into_the_next() {
        let run = SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0,
                           render: Some(rendered(500.0, vec![cue(1, Some((230.0, 250.0))), cue(2, None)], 500.0, true)), ..SetRun::default() };
        let runs = vec![run];
        assert_eq!(place_at(&runs, 100.0), Some(Place { run: 0, at: 120.0 }), "200 s of the set are 240 of the stream");
        assert_eq!(second_at(&runs[0], 240.0), 200.0);
        assert_eq!(place_at(&runs, 300.0), Some(Place { run: 0, at: 370.0 }), "the last row: 240..500 over 200..400");
    }

    #[test]
    fn a_render_that_plays_for_no_time_is_read_by_the_clock() {
        let mut run = runs().remove(0);
        run.render = Some(rendered(0.0, vec![cue(1, Some((190.0, 210.0))), cue(2, None)], 0.0, false));
        assert_eq!(place_at(std::slice::from_ref(&run), 300.0), Some(Place { run: 0, at: 300.0 }), "no anchors: the set's clock");
        assert!(!ready(&run, 0.0, 15.0), "nothing to play yet");
        run.render.as_mut().unwrap().done = true;
        assert!(ready(&run, 0.0, 15.0), "done is done");
        assert!(stretches(std::slice::from_ref(&run)).iter().all(|stretch| matches!(stretch.piece, Piece::Rehearse { .. })), "its ways are rehearsed");
    }

    #[test]
    fn a_joins_tail_is_no_longer_than_the_next_run_plays() {
        let mut runs = runs();
        runs[1].to = 405.0;
        let got = stretches(&runs[..2]);
        assert_eq!(got.last().map(|stretch| stretch.piece.clone()), Some(Piece::Stream { run: 1, start: 0.0, end: 5.0 }));
    }

    #[test]
    fn of_two_stretches_as_near_the_earlier_is_nearest() {
        let at = |second: f64| Stretch { into: 1, second, piece: Piece::Rehearse { from: 0, to: 1 } };
        let got = vec![at(100.0), at(200.0)];
        assert_eq!(stretch_at(&got, 150.0), Some(0));
        assert_eq!(stretch_at(&got, 150.1), Some(1));
    }

    #[test]
    fn a_run_that_cant_play_says_which_track() {
        let runs = runs();
        assert_eq!(cant_play(&runs[0], 0.0), None);
        let refused = SetRun { failed: Some("track 5 has no mix analysis".into()), ..runs[2].clone() };
        assert_eq!(cant_play(&refused, 0.0), Some((5, "track 5 has no mix analysis".into())));
        let vague = SetRun { failed: Some("the disk is full".into()), ..runs[2].clone() };
        assert_eq!(cant_play(&vague, 0.0), Some((4, "the disk is full".into())), "none named: the run's first");
        let mut stopped = rendered(360.0, vec![], 120.0, false);
        stopped.failed = Some("HTTP 404: track 5 is not streamable".into());
        let part = SetRun { render: Some(stopped), ..runs[2].clone() };
        assert_eq!(cant_play(&part, 60.0), None, "what was rendered still plays");
        assert_eq!(cant_play(&part, 120.0).map(|(track, _)| track), Some(5));
        assert_eq!(track_named("track 12x"), Some(12));
        assert_eq!(track_named("no track here"), None);
    }
}
