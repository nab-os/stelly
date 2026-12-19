//! What listening to a set plays next, decided from the set's runs and a
//! cursor: pure, so the player in `listen_player` only drives it.
//!
//! *Whole night* plays the set from a second of its clock; *transitions*
//! plays the stretches `stelly_core::listen::stretches` gives, one after
//! the other. A run rendered plays its stream, a one-track run its own
//! file, a run not rendered yet waits for its render, and a run that can't
//! play is skipped with a mark naming the track that is why. Listening is
//! off while a set is live, and goes on only on Build and Check of the set
//! it began on.

use super::steps::Step;
use crate::ui::dj::Tab;
use stelly_core::api::{SetRenders, SetRun};
use stelly_core::listen::{cant_play, place_at, ready, stretch_at, track_named, Piece, Stretch, READY_AHEAD};
use stelly_core::session::Playing;

/// Why listening is off while a set is live on the session.
pub const LIVE_NOW: &str = "a set is live: listening here would pause it";

/// The elements a key pressed in is typing, not a command to the player.
pub const TYPING_TAGS: [&str; 3] = ["INPUT", "TEXTAREA", "SELECT"];

/// The elements space presses: left to them rather than playing or
/// pausing. N in them still drops a note, as after clicking play.
pub const PRESSABLE_TAGS: [&str; 2] = ["BUTTON", "A"];

/// Why a track a run needs rendered is skipped when the summary lists it
/// as unplayable.
const CANT_FETCH: &str = "can't be fetched to render";

/// How the set is listened to: the whole night from a second of it, or its
/// transitions only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Night,
    Transitions,
}

/// Where listening is: a second of the set's clock, or a stretch of
/// *transitions only* by its index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cursor {
    Night(f64),
    Stretch(usize),
}

/// What to play at a cursor.
#[derive(Clone, Debug, PartialEq)]
pub enum Play {
    /// A run's render, from stream second `at`, to `end` or its own end.
    Stream { run: usize, at: f64, end: Option<f64> },
    /// A one-track run's own file, from its second `at`.
    Track { run: usize, track: i64, at: f64, end: Option<f64> },
    /// A run whose render does not reach far enough yet: wait for it to
    /// reach `end` from `at`, asking for it if there is none.
    Render { run: usize, at: f64, end: f64 },
    /// The two-track rehearsal of a way inside a run not rendered.
    Rehearse { from: i64, to: i64 },
    /// A track that can't play, and why, then go on from `then`.
    Skip { track: i64, why: String, then: Cursor },
    /// Nothing more: the end of the set.
    End,
}

/// What the player is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Now {
    #[default]
    Idle,
    Asking,
    Rendering { ahead: f64 },
    Starting,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

/// One listen to a set: how and where, the playhead's second of the set,
/// what the player is doing, the tracks skipped and why, the id of the
/// play asked for last, and the set's runs as `/renders` last said them.
#[derive(Clone, Debug, PartialEq)]
pub struct Listen {
    pub set: i64,
    pub mode: Mode,
    pub cursor: Cursor,
    pub second: f64,
    pub now: Now,
    pub skipped: Vec<(i64, String)>,
    pub id: u64,
    pub renders: Option<SetRenders>,
}

/// A key the player hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Toggle,
    Note,
}

/// What to play at `cursor`, given the tracks the set's summary can't
/// play. A run the keeper refused, or a render failed at or before the
/// place, is skipped with its track and reason; so is a run not ready yet
/// with a track that can't be fetched to render, rather than waited for.
/// A render that failed further on plays what it rendered, to there, and
/// is skipped from there; a refused run's ways are skipped, not rehearsed.
pub fn what_to_play(runs: &[SetRun], stretches: &[Stretch], cursor: Cursor, unplayable: &[i64]) -> Play {
    match cursor {
        Cursor::Night(second) => {
            let Some(place) = place_at(runs, second) else { return Play::End };
            let run = &runs[place.run];
            let then = Cursor::Night(run.to);
            play_run(run, place.run, place.at, None, then, unplayable)
        }
        Cursor::Stretch(index) => {
            let Some(stretch) = stretches.get(index) else { return Play::End };
            let then = Cursor::Stretch(index + 1);
            match stretch.piece {
                Piece::Stream { run: at_run, start, end } => match runs.get(at_run) {
                    Some(run) => play_run(run, at_run, start, Some(end), then, unplayable),
                    None => Play::End,
                },
                Piece::Rehearse { from, to } => {
                    if let Some((track, why)) = refused_way(runs, from, to) {
                        return Play::Skip { track, why, then };
                    }
                    match [from, to].into_iter().find(|track| unplayable.contains(track)) {
                        Some(track) => Play::Skip { track, why: CANT_FETCH.into(), then },
                        None => Play::Rehearse { from, to },
                    }
                }
            }
        }
    }
}

/// Why the way `from` to `to` can't be rehearsed: the keeper refused the
/// run it lies in, for one of its two tracks, or for no track it names.
fn refused_way(runs: &[SetRun], from: i64, to: i64) -> Option<(i64, String)> {
    let run = runs.iter().find(|run| run.tracks.windows(2).any(|way| way == [from, to]))?;
    let why = run.failed.as_ref()?;
    match track_named(why) {
        Some(track) if track == from || track == to => Some((track, why.clone())),
        Some(_) => None,
        None => Some((from, why.clone())),
    }
}

/// What to play of `run` (index `index`) from stream second `at`, to `end`
/// or its stream's end; `then` is where a skip goes on from.
fn play_run(run: &SetRun, index: usize, at: f64, end: Option<f64>, then: Cursor, unplayable: &[i64]) -> Play {
    if let Some((track, why)) = cant_play(run, at) {
        return Play::Skip { track, why, then };
    }
    if let [track] = run.tracks[..] {
        if unplayable.contains(&track) {
            return Play::Skip { track, why: CANT_FETCH.into(), then };
        }
        return Play::Track { run: index, track, at, end };
    }
    if let Some(render) = run.render.as_ref().filter(|render| render.failed.is_some() && at < render.rendered) {
        let end = end.map_or(render.rendered, |end| end.min(render.rendered));
        return Play::Stream { run: index, at, end: Some(end) };
    }
    let mut wait_to = at + READY_AHEAD;
    if let Some(end) = end {
        wait_to = wait_to.min(end);
    }
    if let Some(render) = run.render.as_ref().filter(|render| render.seconds > 0.0) {
        wait_to = wait_to.min(render.seconds);
    }
    if run.render.is_some() && ready(run, at, wait_to) {
        return Play::Stream { run: index, at, end };
    }
    if let Some(&track) = run.tracks.iter().find(|track| unplayable.contains(track)) {
        return Play::Skip { track, why: CANT_FETCH.into(), then };
    }
    Play::Render { run: index, at, end: wait_to }
}

/// Where to go on once run `run` played to its end: in *whole night*, its
/// end on the set's clock; in *transitions*, the next stretch.
pub fn after_ended(runs: &[SetRun], cursor: Cursor, run: usize) -> Cursor {
    match cursor {
        Cursor::Night(second) => Cursor::Night(runs.get(run).map_or(second, |run| run.to)),
        Cursor::Stretch(index) => Cursor::Stretch(index + 1),
    }
}

/// Where a seek to a second of the set goes: that second, never before the
/// top, in *whole night*; the nearest stretch, the earlier of two as near,
/// in *transitions*. Past the end stays past it, where nothing plays.
pub fn seek(_runs: &[SetRun], stretches: &[Stretch], mode: Mode, second: f64) -> Cursor {
    match mode {
        Mode::Night => Cursor::Night(second.max(0.0)),
        Mode::Transitions => Cursor::Stretch(stretch_at(stretches, second).unwrap_or(0)),
    }
}

/// Switch how `listen` plays, on from its playhead: the same second in
/// *whole night*, the stretch nearest it in *transitions*. The same mode
/// changes nothing.
pub fn set_mode(listen: &mut Listen, runs: &[SetRun], stretches: &[Stretch], mode: Mode) {
    if listen.mode == mode {
        return;
    }
    listen.mode = mode;
    listen.cursor = seek(runs, stretches, mode, listen.second);
}

/// Why listening is off: a set live on the session, which listening here
/// would pause. A session playing no set, or a set that ended, is held.
pub fn blocked(live: Option<&Playing>) -> Option<&'static str> {
    live.filter(|playing| !playing.ended).map(|_| LIVE_NOW)
}

/// The key a press of `key` in an element tagged `tag` is, if any: none
/// while typing, in one of `TYPING_TAGS` or a contenteditable, and no
/// space in one of `PRESSABLE_TAGS`, which presses it.
pub fn key_action(key: &str, tag: &str, editable: bool) -> Option<Key> {
    let among = |tags: &[&str]| tags.iter().any(|listed| listed.eq_ignore_ascii_case(tag));
    if editable || among(&TYPING_TAGS) {
        return None;
    }
    match key {
        "space" if !among(&PRESSABLE_TAGS) => Some(Key::Toggle),
        "note" => Some(Key::Note),
        _ => None,
    }
}

/// The key a press is, as `key_action` says, while the bar is on: none
/// while it is `off`, saying why.
pub fn heard_key(key: &str, tag: &str, editable: bool, off: Option<&str>) -> Option<Key> {
    off.is_none().then(|| key_action(key, tag, editable)).flatten()
}

/// Whether listening to set `set` goes on with the screen showing `tab`,
/// `step` and set `open`: only on Prep's Build or Check of that same set.
pub fn keeps_listening(tab: Tab, step: Option<Step>, open: Option<i64>, set: i64) -> bool {
    tab == Tab::Prep && matches!(step, Some(Step::Build | Step::Check)) && open == Some(set)
}

/// The minute of the set a note at the playhead's `second` is at.
pub fn note_minute(second: f64) -> u32 {
    (second.max(0.0) / 60.0).floor() as u32
}

/// The second of the set `listen` is at, for a note there: while it plays,
/// waits or is paused, and once stopped, where it stopped; none once the
/// set ended or listening failed.
pub fn position(listen: &Listen) -> Option<f64> {
    match listen.now {
        Now::Ended | Now::Failed(_) => None,
        _ => Some(listen.second),
    }
}

/// What the player does once the element says listening is over, for
/// `reason`: the session taken back, or a transition heard on Check,
/// pauses it where it was, the playhead kept; stopped, left or ended
/// leaves it idle. A reason not known changes nothing.
pub fn on_over(now: &Now, reason: &str) -> Now {
    match reason {
        "taken" | "replaced" => Now::Paused,
        "stopped" | "left" | "ended" => Now::Idle,
        _ => now.clone(),
    }
}

/// Whether run `run` is the same in both, so what plays of it can play on:
/// its tracks and its render's key; or its tracks and starts, the new one
/// with no key yet, as while the keeper has not looked at the set since an
/// edit elsewhere in it.
pub fn same_run(old: &SetRenders, new: &SetRenders, run: usize) -> bool {
    match (old.runs.get(run), new.runs.get(run)) {
        (Some(old), Some(new)) => old.tracks == new.tracks && (old.key == new.key || (new.key.is_none() && old.starts == new.starts)),
        _ => false,
    }
}

/// Keep run `run`'s key and render from `old` in `new` while `new` knows
/// no key of it yet and it is the same run, see `same_run`: what plays of
/// it plays on, by its own render's places.
pub fn keep_run(old: &SetRenders, new: &mut SetRenders, run: usize) {
    if !same_run(old, new, run) {
        return;
    }
    let (Some(was), Some(now)) = (old.runs.get(run), new.runs.get_mut(run)) else { return };
    if now.key.is_none() && was.key.is_some() {
        now.key = was.key.clone();
        now.render = was.render.clone();
    }
}

/// Whether the set's places and stretches must be worked out again from
/// `new`: a run moved, its tracks or starts changed, or its render came,
/// went, or has another length or cues. How far a render has got, or
/// whether it failed, moves nothing.
pub fn plan_changed(old: &SetRenders, new: &SetRenders) -> bool {
    let moved = |old: &SetRun, new: &SetRun| {
        let (old_render, new_render) = (old.render.as_ref(), new.render.as_ref());
        (&old.tracks, &old.starts, old.from, old.to) != (&new.tracks, &new.starts, new.from, new.to)
            || old_render.map(|render| (render.seconds, &render.tracks)) != new_render.map(|render| (render.seconds, &render.tracks))
    };
    old.runs.len() != new.runs.len() || old.runs.iter().zip(&new.runs).any(|(old, new)| moved(old, new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dj::Tab;
    use crate::ui::prep::steps::Step;
    use stelly_core::api::{MixCue, MixRender};
    use stelly_core::listen::{stretches, Piece};
    use stelly_core::session::Playing;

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
    fn a_note_goes_wherever_the_bar_has_a_position() {
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(130.0), second: 130.0, now: Now::Playing, skipped: vec![], id: 1, renders: None };
        for now in [Now::Playing, Now::Paused, Now::Idle, Now::Asking, Now::Rendering { ahead: 2.0 }, Now::Starting] {
            assert_eq!(position(&Listen { now, ..listen.clone() }), Some(130.0));
        }
        assert_eq!(position(&Listen { now: Now::Ended, ..listen.clone() }), None);
        assert_eq!(position(&Listen { now: Now::Failed("no".into()), ..listen }), None);
        assert_eq!(note_minute(130.0), 2);
    }

    #[test]
    fn a_run_not_rendered_waits_for_its_render() {
        let runs = runs();
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(100.0), &[]), Play::Stream { run: 0, at: 100.0, end: None });
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(700.0), &[]), Play::Render { run: 2, at: 60.0, end: 75.0 });
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(450.0), &[]), Play::Track { run: 1, track: 3, at: 50.0, end: None });
        let got = stretches(&runs);
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(4), &[]), Play::Render { run: 2, at: 0.0, end: 8.0 }, "a join of a run not rendered waits");
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(5), &[]), Play::Rehearse { from: 4, to: 5 }, "a way inside it is rehearsed");
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(2), &[]), Play::Track { run: 1, track: 3, at: 0.0, end: Some(8.0) });
        assert_eq!(after_ended(&runs, Cursor::Night(390.0), 0), Cursor::Night(400.0));
        assert_eq!(after_ended(&runs, Cursor::Stretch(2), 1), Cursor::Stretch(3));
    }

    #[test]
    fn a_stretch_waits_only_as_far_as_it_plays() {
        let mut runs = runs();
        runs[2].render = Some(rendered(360.0, vec![cue(4, Some((170.0, 190.0))), cue(5, None)], 0.0, false));
        let got = stretches(&runs);
        let way = got.iter().position(|stretch| stretch.into == 5).unwrap();
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(way), &[]), Play::Render { run: 2, at: 162.0, end: 177.0 }, "ready ahead, short of the piece's end");
        runs[2].render.as_mut().unwrap().rendered = 200.0;
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(way), &[]), Play::Stream { run: 2, at: 162.0, end: Some(198.0) });
    }

    #[test]
    fn an_unplayable_track_is_skipped_with_a_mark() {
        let runs = runs();
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(450.0), &[3]),
            Play::Skip { track: 3, why: "can't be fetched to render".into(), then: Cursor::Night(640.0) });
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(700.0), &[5]),
            Play::Skip { track: 5, why: "can't be fetched to render".into(), then: Cursor::Night(1000.0) }, "not rendered and can't be: no wait");
        let mut failed = runs.clone();
        failed[2].failed = Some("track 5 has no mix analysis".into());
        assert_eq!(what_to_play(&failed, &[], Cursor::Night(700.0), &[]),
            Play::Skip { track: 5, why: "track 5 has no mix analysis".into(), then: Cursor::Night(1000.0) });
        let got = stretches(&runs);
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(5), &[5]),
            Play::Skip { track: 5, why: "can't be fetched to render".into(), then: Cursor::Stretch(6) }, "a rehearsal of it too");
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(100.0), &[2]), Play::Stream { run: 0, at: 100.0, end: None }, "rendered already: it plays");
    }

    #[test]
    fn a_render_that_stopped_plays_what_it_rendered_then_skips() {
        let mut runs = runs();
        let render = runs[0].render.as_mut().unwrap();
        (render.rendered, render.done, render.failed) = (300.0, false, Some("HTTP 404: track 2 is not streamable".into()));
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(250.0), &[]), Play::Stream { run: 0, at: 275.0, end: Some(300.0) }, "set 250 s is stream 275 s: plays to where it stopped");
        assert_eq!(what_to_play(&runs, &[], Cursor::Night(270.0), &[]),
            Play::Skip { track: 2, why: "HTTP 404: track 2 is not streamable".into(), then: Cursor::Night(400.0) }, "stream 305 s: past it");
        let render = runs[0].render.as_mut().unwrap();
        render.rendered = 200.0;
        let got = stretches(&runs);
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(0), &[]), Play::Stream { run: 0, at: 182.0, end: Some(200.0) }, "a stretch reaching into the failure");
        render_mut(&mut runs, 0).rendered = 100.0;
        assert!(matches!(what_to_play(&runs, &got, Cursor::Stretch(0), &[]), Play::Skip { track: 2, then: Cursor::Stretch(1), .. }));
    }

    fn render_mut(runs: &mut [SetRun], run: usize) -> &mut MixRender {
        runs[run].render.as_mut().unwrap()
    }

    #[test]
    fn a_wait_reaches_no_further_than_the_render() {
        let mut runs = runs();
        runs[2].render = Some(rendered(70.0, vec![cue(4, Some((30.0, 40.0))), cue(5, None)], 0.0, false));
        let at_of = |second: f64| match what_to_play(&runs, &[], Cursor::Night(second), &[]) {
            Play::Render { at, end, .. } => (at, end),
            other => panic!("{other:?}"),
        };
        let (at, end) = at_of(645.0);
        assert_eq!(end, at + READY_AHEAD);
        let (at, end) = at_of(990.0);
        assert!(at > 70.0 - READY_AHEAD, "{at}");
        assert_eq!(end, 70.0, "its end is as far as there is");
    }

    #[test]
    fn a_refused_runs_ways_are_skipped_not_rehearsed() {
        let mut runs = runs();
        runs.push(SetRun { tracks: vec![6, 7, 8], starts: vec![1000.0, 1100.0, 1200.0], from: 1000.0, to: 1300.0, ..SetRun::default() });
        runs[3].failed = Some("track 8 has no mix analysis".into());
        let got = stretches(&runs);
        let way = |into: i64| got.iter().position(|stretch| stretch.into == into && matches!(stretch.piece, Piece::Rehearse { .. })).unwrap();
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(way(7)), &[]), Play::Rehearse { from: 6, to: 7 }, "a way without the track named");
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(way(8)), &[]),
            Play::Skip { track: 8, why: "track 8 has no mix analysis".into(), then: Cursor::Stretch(way(8) + 1) });
        runs[3].failed = Some("the disk is full".into());
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(way(7)), &[]),
            Play::Skip { track: 6, why: "the disk is full".into(), then: Cursor::Stretch(way(7) + 1) }, "no track named: every way of it");
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(5), &[]), Play::Rehearse { from: 4, to: 5 }, "another run's way");
    }

    #[test]
    fn seeking_past_the_end_ends_the_set() {
        let runs = runs();
        let got = stretches(&runs);
        assert_eq!(seek(&runs, &got, Mode::Night, 5000.0), Cursor::Night(5000.0));
        assert_eq!(what_to_play(&runs, &got, Cursor::Night(5000.0), &[]), Play::End);
        assert_eq!(seek(&runs, &got, Mode::Night, -30.0), Cursor::Night(0.0));
        assert_eq!(seek(&runs, &got, Mode::Transitions, 600.0), Cursor::Stretch(3));
        assert_eq!(what_to_play(&runs, &got, Cursor::Stretch(6), &[]), Play::End);
        assert_eq!(what_to_play(&[], &[], Cursor::Night(0.0), &[]), Play::End, "a set with no runs");
        assert_eq!(note_minute(3599.9), 59);
    }

    #[test]
    fn listening_is_off_while_a_set_is_live() {
        let live = Playing { id: 3, ended: false, ..Playing::default() };
        assert_eq!(blocked(Some(&live)), Some(LIVE_NOW));
        assert_eq!(blocked(Some(&Playing { ended: true, ..live })), None);
        assert_eq!(blocked(None), None);
        assert!(keeps_listening(Tab::Prep, Some(Step::Check), Some(3), 3));
        assert!(keeps_listening(Tab::Prep, Some(Step::Build), Some(3), 3));
        assert!(!keeps_listening(Tab::Prep, Some(Step::Ready), Some(3), 3));
        assert!(!keeps_listening(Tab::Live, Some(Step::Check), Some(3), 3));
        assert!(!keeps_listening(Tab::Prep, Some(Step::Check), Some(4), 3), "another set opened");
    }

    #[test]
    fn keys_are_heard_only_outside_text() {
        assert_eq!(key_action("space", "BODY", false), Some(Key::Toggle));
        assert_eq!(key_action("note", "DIV", false), Some(Key::Note));
        for tag in TYPING_TAGS {
            assert_eq!(key_action("note", tag, false), None, "{tag}");
            assert_eq!(key_action("space", tag, false), None, "{tag}");
        }
        for tag in PRESSABLE_TAGS {
            assert_eq!(key_action("space", tag, false), None, "space presses the {tag}");
            assert_eq!(key_action("note", tag, false), Some(Key::Note), "a note after clicking play, focus on the {tag}");
        }
        assert_eq!(key_action("note", "DIV", true), None, "contenteditable");
        assert_eq!(key_action("space", "DIV", true), None, "contenteditable");
        assert_eq!(key_action("other", "BODY", false), None);
    }

    #[test]
    fn a_session_taken_back_stops_listening_where_it_was() {
        assert_eq!(on_over(&Now::Playing, "taken"), Now::Paused, "the playhead stays");
        assert_eq!(on_over(&Now::Playing, "replaced"), Now::Paused, "a transition heard on Check: paused where it was");
        assert_eq!(on_over(&Now::Rendering { ahead: 3.0 }, "left"), Now::Idle);
        assert_eq!(on_over(&Now::Playing, "stopped"), Now::Idle);
        assert_eq!(on_over(&Now::Ended, "ended"), Now::Idle);
        assert_eq!(on_over(&Now::Starting, "something new"), Now::Starting, "a reason not known changes nothing");
    }

    #[test]
    fn a_run_plays_on_while_its_tracks_and_key_are_the_same() {
        let old = SetRenders { revision: 4, runs: runs() };
        let mut new = SetRenders { revision: 5, runs: runs() };
        new.runs[2].render = Some(rendered(360.0, vec![], 10.0, false));
        assert!(same_run(&old, &new, 0), "a note added: the runs are as they were");
        assert!(same_run(&old, &new, 2), "a render begun is the same run");
        new.runs[2].key = Some("d".into());
        assert!(!same_run(&old, &new, 2), "a way changed: another render");
        new.runs[1].tracks = vec![6];
        assert!(!same_run(&old, &new, 1), "another track");
        assert!(!same_run(&old, &new, 3), "a run neither has");
        new.runs.truncate(1);
        assert!(!same_run(&old, &new, 2), "a run gone");
    }

    #[test]
    fn a_run_not_looked_at_since_an_edit_elsewhere_plays_on() {
        let old = SetRenders { revision: 4, runs: runs() };
        let mut new = SetRenders { revision: 5, runs: runs() };
        (new.runs[0].key, new.runs[0].render) = (None, None);
        assert!(same_run(&old, &new, 0), "no key yet, the same tracks and starts");
        keep_run(&old, &mut new, 0);
        assert_eq!(new.runs[0], old.runs[0], "its key and render kept");
        let mut moved = SetRenders { revision: 5, runs: runs() };
        (moved.runs[0].key, moved.runs[0].starts) = (None, vec![0.0, 210.0]);
        assert!(!same_run(&old, &moved, 0), "its tracks start elsewhere: another run");
        keep_run(&old, &mut moved, 0);
        assert_eq!(moved.runs[0].key, None, "nothing kept");
    }

    #[test]
    fn keys_are_not_heard_while_the_bar_is_off() {
        assert_eq!(heard_key("space", "BODY", false, None), Some(Key::Toggle));
        assert_eq!(heard_key("note", "BODY", false, None), Some(Key::Note));
        assert_eq!(heard_key("space", "BODY", false, Some(LIVE_NOW)), None);
        assert_eq!(heard_key("note", "BODY", false, Some("no tracks to play yet")), None);
        assert_eq!(heard_key("note", "INPUT", false, None), None);
    }

    #[test]
    fn the_plan_is_made_again_when_a_renders_cues_change() {
        let old = SetRenders { revision: 4, runs: runs() };
        let mut new = old.clone();
        new.revision = 5;
        assert!(!plan_changed(&old, &new), "a new revision alone: the same plan");
        new.runs[0].render.as_mut().unwrap().rendered = 250.0;
        new.runs[0].render.as_mut().unwrap().done = false;
        assert!(!plan_changed(&old, &new), "how far it rendered moves no place");
        new.runs[2].render = Some(rendered(360.0, vec![cue(4, Some((170.0, 190.0))), cue(5, None)], 0.0, false));
        assert!(plan_changed(&old, &new), "a render arrived: its way plays from its stream now");
        let mut cues = old.clone();
        cues.runs[0].render.as_mut().unwrap().tracks[0].transition = Some((180.0, 200.0));
        assert!(plan_changed(&old, &cues), "the same run rendered with its way elsewhere");
        let mut moved = old.clone();
        moved.runs[1].to = 660.0;
        assert!(plan_changed(&old, &moved));
        let mut fewer = old.clone();
        fewer.runs.pop();
        assert!(plan_changed(&old, &fewer));
    }

    #[test]
    fn switching_mode_plays_on_from_the_playhead() {
        let runs = runs();
        let got = stretches(&runs);
        let mut listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(600.0), second: 600.0, now: Now::Playing, skipped: vec![], id: 1, renders: None };
        set_mode(&mut listen, &runs, &got, Mode::Transitions);
        assert_eq!((listen.mode, listen.cursor), (Mode::Transitions, Cursor::Stretch(3)), "the nearest stretch");
        listen.second = 650.0;
        set_mode(&mut listen, &runs, &got, Mode::Night);
        assert_eq!((listen.mode, listen.cursor), (Mode::Night, Cursor::Night(650.0)), "where the playhead is");
        let before = listen.clone();
        set_mode(&mut listen, &runs, &got, Mode::Night);
        assert_eq!(listen, before, "the same mode changes nothing");
    }
}
