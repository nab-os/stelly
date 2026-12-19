//! The listen bar on Build and Check: play or pause the set, *whole
//! night* or *transitions*, where listening is and what it plays, waits
//! for or skipped, a note at the playhead, and stop; with the playhead on
//! the night and the clock's strip to seek on while it plays. Listening is
//! off, every control with it, while a set is live, and says why.
//!
//! The note button, or N, captures the minute of the playhead and opens an
//! input under the bar; Enter or "add" adds the note as one edit, Escape
//! drops it, and listening plays on meanwhile.

use super::editor::at_words;
use super::layout::{Layout, AXIS_H, AXIS_Y, HEIGHT};
use super::listen::{blocked, note_minute, position, Cursor, Listen, Mode, Now};
use super::listen_player::{self, holds, play, seek, set_mode, stop, toggle, Listening, OLD_SERVER};
use super::steps::unplayables_in;
use super::{summary_at, Prepping};
use crate::api::TrackMeta;
use crate::ui::icons;
use crate::ui::player::Player;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use stelly_core::listen::{place_at, stretches, READY_AHEAD};
use stelly_core::api::{unplayable, Unavailable, Unplayable};
use stelly_core::session::Playing;
use stelly_core::sets::{starts, SetDoc, SetEdit};

/// Why notes can't be added, done or removed: a build is running, which
/// any edit would cancel.
pub const BUILDING: &str = "a build is running: notes wait for it";

/// Whether set `set` is being listened to: playing, waiting or paused.
pub fn listening_to(listen: Option<&Listen>, set: i64) -> bool {
    listen.is_some_and(|listen| listen.set == set && holds(&listen.now))
}

/// Where the playhead of `listen` is drawn on the night `laid` of set
/// `set`: while listening to that set plays, waits or is paused, kept
/// inside the drawing; none for another set, or once stopped or ended.
pub fn playhead_x(laid: &Layout, listen: Option<&Listen>, set: i64) -> Option<f32> {
    let listen = listen.filter(|_| listening_to(listen, set))?;
    Some(laid.x_at(listen.second).clamp(0.0, laid.width))
}

/// The minute of the note being written for set `set`: none for a note
/// begun on another set.
pub fn draft_minute(draft: Option<(i64, u32)>, set: i64) -> Option<u32> {
    draft.filter(|(drafted, _)| *drafted == set).map(|(_, minute)| minute)
}

/// The edit adding the note being written, `draft`, with `text`, to set
/// `set`: only to the set it was begun on; empty text is no text.
pub fn note_edit(draft: Option<(i64, u32)>, set: i64, text: &str) -> Option<SetEdit> {
    let minute = draft_minute(draft, set)?;
    let text = text.trim();
    Some(SetEdit::NoteAdd { minute, text: (!text.is_empty()).then(|| text.to_string()) })
}

/// The second of the set a click `x` pixels along the clock's strip is
/// at, never before the top.
pub fn scrub_second(x: f64, per_second: f32) -> f64 {
    x.max(0.0) / f64::from(per_second.max(f32::MIN_POSITIVE))
}

/// A track by its title, «Tune», or "track 9" while it is not known.
fn named(titles: &HashMap<i64, TrackMeta>, track: i64) -> String {
    titles.get(&track).map(|meta| format!("«{}»", meta.title)).unwrap_or_else(|| format!("track {track}"))
}

/// The longest a skip's reason is said, in characters.
const SKIP_WORDS_MAX: usize = 80;

/// Why `track` was skipped, said short: what the set's `unplayables`, or
/// the server's failure `why` itself, say of it, else `why` cut before any
/// answer it quotes and to `SKIP_WORDS_MAX`.
pub fn skip_words(track: i64, why: &str, unplayables: &[Unplayable]) -> String {
    let read = unplayable(why).filter(|read| read.track == track && read.why != Unavailable::Unknown);
    if let Some(known) = unplayables.iter().find(|known| known.track == track).copied().or(read) {
        return known.why.words().to_string();
    }
    let said = why.split('{').next().unwrap_or(why).trim_end().trim_end_matches(':').trim_end();
    if said.chars().count() <= SKIP_WORDS_MAX {
        return said.to_string();
    }
    let cut: String = said.chars().take(SKIP_WORDS_MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What the bar says of `listen` of set `doc`: the playhead's clock time
/// and what plays there, is waited for, or was skipped last; the end of
/// the set; or why listening failed.
pub fn where_words(listen: &Listen, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>, unplayables: &[Unplayable]) -> String {
    let clock = at_words(doc, note_minute(listen.second));
    let starts = starts(doc);
    let playing = starts.iter().rposition(|start| *start <= listen.second).or((!starts.is_empty()).then_some(0)).and_then(|row| doc.tracks.get(row));
    let track = playing.map(|row| named(titles, row.id));
    let with_track = |words: &str| match &track {
        Some(track) if words.is_empty() => format!("{clock} · {track}"),
        Some(track) => format!("{clock} · {words} · {track}"),
        None if words.is_empty() => clock.clone(),
        None => format!("{clock} · {words}"),
    };
    match &listen.now {
        Now::Ended => "end of the set".into(),
        Now::Failed(why) => why.clone(),
        Now::Rendering { ahead } => format!("{clock} · rendering… {ahead:.0} s of {READY_AHEAD:.0} ready"),
        Now::Asking => format!("{clock} · asking the server for the set…"),
        Now::Starting => with_track("starting"),
        Now::Playing => match listen.skipped.last().filter(|(skipped, _)| skip_fresh(listen, *skipped)) {
            Some((skipped, why)) => format!("{clock} · skipped {}: {}", named(titles, *skipped), skip_words(*skipped, why, unplayables)),
            None => with_track(""),
        },
        Now::Paused => with_track("paused"),
        Now::Idle => with_track("stopped"),
    }
}

/// Why listening to `doc` is off: a set `live` on the session, no tracks,
/// or a server too old to say the set's runs; none when it can play.
pub fn disabled_words(doc: &SetDoc, live: Option<&Playing>, old_server: bool) -> Option<&'static str> {
    if let Some(why) = blocked(live) {
        return Some(why);
    }
    if doc.tracks.is_empty() {
        return Some("no tracks to play yet");
    }
    old_server.then_some(OLD_SERVER)
}

/// The tracks listening to set `set` skipped, each once.
pub fn skipped_on(listen: Option<&Listen>, set: i64) -> Vec<i64> {
    let mut skipped = Vec::new();
    for (track, _) in listen.filter(|listen| listen.set == set).map(|listen| listen.skipped.as_slice()).unwrap_or_default() {
        if !skipped.contains(track) {
            skipped.push(*track);
        }
    }
    skipped
}

/// The tracks marked on the night as can't play: those the summary says,
/// and those listening `skipped`.
pub fn with_skipped(unplayable: &[i64], skipped: &[i64]) -> Vec<i64> {
    let mut marked = unplayable.to_vec();
    marked.extend(skipped.iter().filter(|track| !unplayable.contains(track)));
    marked
}

/// How long, in the set's seconds past the run a skipped track lay in,
/// the bar still says it was skipped.
const SKIP_SAID: f64 = 60.0;

/// Whether the bar still says listening skipped `track`: while the
/// playhead is in the run it lay in, or just past it, where listening went
/// on; always while the runs are not known. The night's hatching keeps the
/// mark after.
fn skip_fresh(listen: &Listen, track: i64) -> bool {
    let Some(renders) = listen.renders.as_ref() else { return true };
    let runs = &renders.runs;
    let Some(run) = runs.iter().find(|run| run.tracks.contains(&track)) else { return false };
    (run.from..run.to + SKIP_SAID).contains(&listen.second)
}

/// Where "skip ahead" goes from a wait for a render: in *whole night*, the
/// end of the run waited for; in *transitions*, the next stretch further
/// on in the set. None without the runs, or with nothing further on.
pub fn skip_ahead(listen: &Listen) -> Option<f64> {
    let runs = &listen.renders.as_ref()?.runs;
    match listen.cursor {
        Cursor::Night(_) => place_at(runs, listen.second).map(|place| runs[place.run].to),
        Cursor::Stretch(index) => {
            let stretches = stretches(runs);
            let here = stretches.get(index)?.second;
            stretches.iter().skip(index + 1).find(|stretch| stretch.second > here).map(|stretch| stretch.second)
        }
    }
}

/// Play set `doc` from its `second`: the listen to it going on goes there,
/// in its mode; else a new one, in the mode chosen before it, the whole
/// night unless another was.
pub(super) fn play_here(listening: Listening, doc: &SetDoc, second: f64) {
    if listening.listen.peek().as_ref().is_some_and(|listen| listen.set == doc.id) {
        seek(listening, second);
    } else {
        play(listening, doc, *listening.mode.peek(), second);
    }
}

/// How many bars are shown: space and N are heard while any is, whichever
/// of Build's and Check's mounts before the other unmounts.
static BARS: AtomicUsize = AtomicUsize::new(0);

/// The listen bar for set `doc`, its tracks' `titles` to say what plays.
#[component]
pub(super) fn ListenBar(doc: SetDoc, titles: HashMap<i64, TrackMeta>) -> Element {
    let listening = use_context::<Listening>();
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    use_hook(|| BARS.fetch_add(1, Ordering::Relaxed));
    use_effect(|| listen_player::keys(true));
    use_drop(|| {
        let left = BARS.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        listen_player::keys(left > 0);
    });
    let mut text = use_signal(String::new);
    let mut draft = listening.draft;

    let listen = listening.listen.read().clone().filter(|listen| listen.set == doc.id);
    let live = player.set.read().clone();
    let old_server = listen.as_ref().is_some_and(|listen| listen.now == Now::Failed(OLD_SERVER.into()));
    let off = disabled_words(&doc, live.as_ref(), old_server);
    let sounding = listen.as_ref().is_some_and(|listen| holds(&listen.now) && listen.now != Now::Paused);
    let listens = listen.as_ref().is_some_and(|listen| holds(&listen.now));
    // Chosen before anything of the set played, the mode is kept for its
    // first play.
    let mode = listen.as_ref().map(|listen| listen.mode).unwrap_or_else(|| (listening.mode)());
    let at = listen.as_ref().and_then(position);
    let building = (prepping.drafting)().is_some();
    let noting = draft_minute(draft(), doc.id).filter(|_| off.is_none());
    let ahead = listen.as_ref().filter(|listen| matches!(listen.now, Now::Rendering { .. })).and_then(skip_ahead);
    let words = match (off, &listen) {
        (Some(off), _) => off.to_string(),
        (None, Some(listen)) => where_words(listen, &doc, &titles, &unplayables_in(&doc, summary_at(prepping.summary.read().as_ref(), &doc).as_ref())),
        (None, None) => "plays the set's own mix, from the top".to_string(),
    };
    let note_title = match (at, building) {
        (_, true) => BUILDING,
        (None, false) => "play the set, or a track from its card, first: a note goes at the playhead",
        (Some(_), false) => "note what's at the playhead (N)",
    };

    let add = {
        let doc_id = doc.id;
        move || {
            // Not while a set is live, nor on a set other than the bar's.
            let open = prepping.doc.peek().as_ref().is_some_and(|doc| doc.id == doc_id);
            if off.is_some() || !open {
                return;
            }
            if let Some(edit) = note_edit(*draft.peek(), doc_id, &text.peek()) {
                prepping.edit(edit);
            }
            draft.set(None);
            text.set(String::new());
        }
    };
    let mut cancel = move || {
        draft.set(None);
        text.set(String::new());
    };

    rsx! {
        div { class: "listen-bar",
            button {
                class: "icon-btn listen-play",
                disabled: off.is_some(),
                title: if sounding { "pause (space)" } else { "play the set (space)" },
                onclick: {
                    let doc = doc.clone();
                    move |_| toggle(listening, &doc)
                },
                if sounding { {icons::pause()} } else { {icons::play()} }
            }
            div { class: "segmented listen-mode",
                for (each, name, title) in [(Mode::Night, "whole night", "play the set as the night plays"), (Mode::Transitions, "transitions", "play each transition, a little either side")] {
                    button {
                        class: if mode == each { "active" } else { "" },
                        disabled: off.is_some(),
                        title,
                        onclick: {
                            let doc = doc.clone();
                            move |_| set_mode(listening, &doc, each)
                        },
                        "{name}"
                    }
                }
            }
            button {
                class: "chip listen-note-btn",
                disabled: off.is_some() || at.is_none() || building || noting.is_some(),
                title: note_title,
                onclick: {
                    let doc = doc.clone();
                    move |_| listen_player::note(listening, &doc)
                },
                "note (N)"
            }
            button {
                class: "icon-btn listen-stop",
                disabled: !listens,
                title: "stop listening; the session plays on if it was",
                onclick: move |_| stop(listening, "stopped"),
                {icons::stop()}
            }
            span { class: "listen-where ellipsis", title: "{words}", "{words}" }
            if let Some(second) = ahead {
                button {
                    class: "chip listen-skip",
                    title: "don't wait for this render: play on from after it",
                    onclick: move |_| seek(listening, second),
                    "skip ahead"
                }
            }
            if let Some(minute) = noting {
                div { class: "listen-note",
                    input {
                        class: "search",
                        placeholder: "what's at {at_words(&doc, minute)}? (optional)",
                        // Not bound to `text`: the bar draws again as the
                        // playhead moves, and a value written back while
                        // typing loses keys. The box closes once the note
                        // is added or cancelled.
                        maxlength: "200",
                        autofocus: true,
                        oninput: move |event| text.set(event.value()),
                        onkeydown: {
                            let mut add = add;
                            move |event: KeyboardEvent| {
                                if event.key() == Key::Enter {
                                    add();
                                } else if event.key() == Key::Escape {
                                    cancel();
                                }
                            }
                        },
                    }
                    button {
                        class: "chip primary",
                        disabled: building || off.is_some(),
                        title: "add the note at {at_words(&doc, minute)}",
                        onclick: {
                            let mut add = add;
                            move |_| add()
                        },
                        "add"
                    }
                    button { class: "chip", onclick: move |_| cancel(), "cancel" }
                }
            }
        }
    }
}

/// The playhead of listening to set `set` on the night `laid`, for
/// `Timeline`: its own component, so the playhead moving redraws only it,
/// not the night nor the step.
#[component]
pub(super) fn Playhead(set: i64, laid: Layout) -> Element {
    let listening = use_context::<Listening>();
    let x = playhead_x(&laid, listening.listen.read().as_ref(), set);
    rsx! {
        if let Some(x) = x {
            line { class: "prep-playhead", x1: "{x}", x2: "{x}", y1: "0", y2: "{HEIGHT}" }
        }
    }
}

/// What the steps redraw on from listening to set `set`: whether it is
/// listened to, which puts the seek strip over the clock, and the tracks it
/// skipped; it changes seldom, not with every move of the playhead.
pub(super) fn use_heard(set: i64) -> Memo<(bool, Vec<i64>)> {
    let listening = use_context::<Listening>();
    use_memo(use_reactive!(|set| {
        let listen = listening.listen.read();
        (listening_to(listen.as_ref(), set), skipped_on(listen.as_ref(), set))
    }))
}

/// While the night has a playhead: the clock's strip, all of it, seeks
/// to where it is clicked; the transitions keep their bars above it. Over
/// the drawing `width` wide at `per_second`.
#[component]
pub(super) fn ListenScrub(width: f32, per_second: f32) -> Element {
    let listening = use_context::<Listening>();
    rsx! {
        div {
            class: "listen-scrub",
            style: "left: 0px; top: {AXIS_Y}px; height: {AXIS_H}px; width: {width}px",
            title: "click to play from here",
            onclick: move |event: Event<MouseData>| seek(listening, scrub_second(event.element_coordinates().x, per_second)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::{layout, Zoom};
    use super::super::listen::{Cursor, Listen, Mode, Now};
    use super::super::listen_player::OLD_SERVER;
    use super::super::tests::set;
    use super::*;
    use stelly_core::listen::stretches;
    use stelly_core::sets::SetEdit;
    use crate::api::TrackMeta;
    use std::collections::HashMap;
    use super::super::listen::LIVE_NOW;
    use stelly_core::session::Playing;
    use stelly_core::sets::{starts, SetDoc, SetTrack};

    #[test]
    fn the_playhead_is_drawn_for_this_set_only() {
        let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), lengths: vec![Some(240.0); 2], ..set() };
        let laid = layout(&doc, &starts(&doc), &|_| Some(0.5), Zoom::Night, 1800.0);
        let listen = Listen { set: doc.id, mode: Mode::Night, cursor: Cursor::Night(120.0), second: 120.0, now: Now::Playing, skipped: vec![], id: 1, renders: None };
        assert_eq!(playhead_x(&laid, Some(&listen), doc.id), Some(laid.x_at(120.0)));
        assert_eq!(playhead_x(&laid, Some(&listen), doc.id + 1), None);
        assert_eq!(playhead_x(&laid, Some(&Listen { now: Now::Idle, ..listen }), doc.id), None, "stopped: no playhead");
        assert_eq!(scrub_second(300.0, 0.5), 600.0);
        assert_eq!(scrub_second(-4.0, 0.5), 0.0);
    }

    #[test]
    fn the_bar_says_what_it_plays_waits_for_or_skipped() {
        let doc = set();
        let titles = HashMap::from([(3, TrackMeta { track_id: 3, title: "Tune".into(), ..TrackMeta::default() })]);
        let base = Listen { set: doc.id, mode: Mode::Night, cursor: Cursor::Night(600.0), second: 600.0, now: Now::Rendering { ahead: 4.0 }, skipped: vec![], id: 1, renders: None };
        assert_eq!(where_words(&base, &doc, &titles, &[]), "23:10 · rendering… 4 s of 15 ready");
        let skipped = Listen { now: Now::Playing, skipped: vec![(3, "is no longer available".into())], ..base.clone() };
        assert_eq!(where_words(&skipped, &doc, &titles, &[]), "23:10 · skipped «Tune»: is no longer available");
        assert_eq!(where_words(&Listen { now: Now::Ended, ..base }, &doc, &titles, &[]), "end of the set");
        let live = Playing { id: 9, ..Playing::default() };
        assert_eq!(disabled_words(&doc, Some(&live), false), Some(LIVE_NOW));
        assert_eq!(disabled_words(&doc, None, false), Some("no tracks to play yet"));
        let tracked = SetDoc { tracks: vec![SetTrack { id: 1, ..SetTrack::default() }], ..doc };
        assert_eq!(disabled_words(&tracked, None, true), Some("this server can't play a set here — update it"));
        assert_eq!(disabled_words(&tracked, None, false), None);
        assert_eq!(OLD_SERVER, "this server can't play a set here — update it");
    }

    #[test]
    fn the_bar_says_each_state_with_the_track_at_the_playhead() {
        let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), lengths: vec![Some(240.0); 2], ..set() };
        let titles = HashMap::from([(1, TrackMeta { track_id: 1, title: "Intro".into(), ..TrackMeta::default() })]);
        let second = starts(&doc)[1] + 1.0;
        let clock = at_words(&doc, note_minute(second));
        let at = |now: Now| Listen { set: doc.id, mode: Mode::Night, cursor: Cursor::Night(second), second, now, skipped: vec![], id: 1, renders: None };
        assert_eq!(where_words(&at(Now::Playing), &doc, &titles, &[]), format!("{clock} · track 2"), "a title not known yet");
        assert_eq!(where_words(&at(Now::Paused), &doc, &titles, &[]), format!("{clock} · paused · track 2"));
        assert_eq!(where_words(&at(Now::Idle), &doc, &titles, &[]), format!("{clock} · stopped · track 2"));
        assert_eq!(where_words(&at(Now::Starting), &doc, &titles, &[]), format!("{clock} · starting · track 2"));
        assert_eq!(where_words(&at(Now::Asking), &doc, &titles, &[]), format!("{clock} · asking the server for the set…"));
        assert_eq!(where_words(&Listen { second: 10.0, ..at(Now::Playing) }, &doc, &titles, &[]), "23:00 · «Intro»");
        assert_eq!(where_words(&at(Now::Failed(OLD_SERVER.into())), &doc, &titles, &[]), OLD_SERVER);
    }

    #[test]
    fn a_skip_says_why_in_a_few_words() {
        let raw = r#"fetching track 7: HTTP 404: track 7 is not streamable, likely delisted: no url in the answer: {"bit_depth":16}"#;
        assert_eq!(skip_words(7, raw, &[Unplayable { track: 7, why: Unavailable::Gone }]), "is no longer available");
        assert_eq!(skip_words(7, raw, &[]), "is no longer available", "read from the server's own words");
        assert_eq!(skip_words(8, raw, &[]), "fetching track 7: HTTP 404: track 7 is not streamable, likely delisted: no url…", "another track's failure");
        assert_eq!(skip_words(7, "the disk is full", &[Unplayable { track: 8, why: Unavailable::Gone }]), "the disk is full");
        assert_eq!(skip_words(7, "no url: {}", &[]), "no url");
    }

    #[test]
    fn skipped_tracks_are_marked_on_their_own_set() {
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(0.0), second: 0.0, now: Now::Playing, skipped: vec![(7, "gone".into()), (2, "gone".into()), (7, "other".into())], id: 1, renders: None };
        assert_eq!(skipped_on(Some(&listen), 3), vec![7, 2]);
        assert_eq!(with_skipped(&[2, 5], &skipped_on(Some(&listen), 3)), vec![2, 5, 7]);
        assert_eq!(with_skipped(&[2, 5], &skipped_on(Some(&listen), 4)), vec![2, 5], "another set's skips");
        assert_eq!(skipped_on(None, 3), Vec::<i64>::new());
        assert!(listening_to(Some(&listen), 3));
        assert!(!listening_to(Some(&listen), 4));
        assert!(!listening_to(Some(&Listen { now: Now::Idle, ..listen }), 3), "stopped");
    }

    #[test]
    fn a_skip_is_said_until_the_playhead_leaves_the_run_after_it() {
        use stelly_core::api::{SetRenders, SetRun};
        let doc = set();
        let runs = vec![
            SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0, ..SetRun::default() },
            SetRun { tracks: vec![3], starts: vec![400.0], from: 400.0, to: 600.0, ..SetRun::default() },
            SetRun { tracks: vec![4], starts: vec![600.0], from: 600.0, to: 800.0, ..SetRun::default() },
        ];
        let at = |second: f64| Listen {
            set: doc.id, mode: Mode::Night, cursor: Cursor::Night(second), second, now: Now::Playing,
            skipped: vec![(2, "gone".into())], id: 1, renders: Some(SetRenders { revision: 5, runs: runs.clone() }),
        };
        let titles = HashMap::new();
        assert_eq!(where_words(&at(420.0), &doc, &titles, &[]), "23:07 · skipped track 2: gone", "just after, in the run listening went on in");
        assert_eq!(where_words(&at(470.0), &doc, &titles, &[]), "23:07", "a minute on, the bar says what plays again");
        assert_eq!(where_words(&at(650.0), &doc, &titles, &[]), "23:10", "a run further on: the bar says what plays");
    }

    #[test]
    fn a_note_begun_on_one_set_never_lands_on_another() {
        assert_eq!(draft_minute(Some((3, 12)), 3), Some(12));
        assert_eq!(draft_minute(Some((3, 12)), 4), None);
        assert_eq!(note_edit(Some((3, 12)), 4, "muddy"), None, "set A's draft does not add to set B");
        assert_eq!(note_edit(None, 3, "muddy"), None);
        assert_eq!(note_edit(Some((3, 12)), 3, "  muddy "), Some(SetEdit::NoteAdd { minute: 12, text: Some("muddy".into()) }));
        assert_eq!(note_edit(Some((3, 12)), 3, "   "), Some(SetEdit::NoteAdd { minute: 12, text: None }));
    }

    #[test]
    fn skip_ahead_goes_past_the_render_waited_for() {
        use stelly_core::api::{SetRenders, SetRun};
        let runs = vec![
            SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0, ..SetRun::default() },
            SetRun { tracks: vec![3, 4], starts: vec![400.0, 600.0], from: 400.0, to: 800.0, ..SetRun::default() },
        ];
        let renders = SetRenders { revision: 5, runs };
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(250.0), second: 250.0, now: Now::Rendering { ahead: 0.0 }, skipped: vec![], id: 1, renders: Some(renders.clone()) };
        assert_eq!(skip_ahead(&listen), Some(400.0), "the end of the run");
        assert_eq!(skip_ahead(&Listen { second: 900.0, ..listen.clone() }), None, "past the end");
        assert_eq!(skip_ahead(&Listen { renders: None, ..listen.clone() }), None, "no runs yet");
        // Not rendered: the way 1→2 rehearsed at 200, the join's two pieces
        // at 400, the way 3→4 rehearsed at 600.
        let all: Vec<f64> = stretches(&renders.runs).iter().map(|stretch| stretch.second).collect();
        assert_eq!(all, vec![200.0, 400.0, 400.0, 600.0]);
        let on = |index: usize| skip_ahead(&Listen { mode: Mode::Transitions, cursor: Cursor::Stretch(index), ..listen.clone() });
        assert_eq!(on(0), Some(400.0));
        assert_eq!(on(1), Some(600.0), "past the join's other piece, at the same second");
        assert_eq!(on(3), None, "nothing further on");
    }
}
