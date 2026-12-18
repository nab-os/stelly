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
use super::layout::{hit_spans, Bar, Layout, AXIS_H, PLOT_H};
use super::listen::{blocked, note_minute, position, Listen, Mode, Now};
use super::listen_player::{self, holds, play, seek, set_mode, stop, toggle, Listening, OLD_SERVER};
use super::Prepping;
use crate::api::TrackMeta;
use crate::ui::icons;
use crate::ui::player::Player;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use stelly_core::listen::{place_at, stretches, READY_AHEAD};
use stelly_core::session::Playing;
use stelly_core::sets::{starts, SetDoc, SetEdit};

/// Where the playhead of `listen` is drawn on the night `laid` of set
/// `set`: while listening to that set plays, waits or is paused, kept
/// inside the drawing; none for another set, or once stopped or ended.
pub fn playhead_x(laid: &Layout, listen: Option<&Listen>, set: i64) -> Option<f32> {
    let listen = listen.filter(|listen| listen.set == set && holds(&listen.now))?;
    Some(laid.x_at(listen.second).clamp(0.0, laid.width))
}

/// The second of the set a click `x` pixels along the clock's strip is
/// at, never before the top.
pub fn scrub_second(x: f64, per_second: f32) -> f64 {
    x.max(0.0) / f64::from(per_second.max(f32::MIN_POSITIVE))
}

/// The pieces of the clock's strip, as left edge and width, that seek
/// across a drawing `width` wide: all of it but `holes`, where the
/// transitions answer a click, see `layout::hit_spans`.
pub fn scrub_pieces(width: f32, holes: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut holes: Vec<(f32, f32)> = holes.iter().map(|(x, w)| (x.max(0.0), (x + w).min(width))).filter(|(from, to)| to > from).collect();
    holes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut pieces = Vec::new();
    let mut at = 0.0_f32;
    for (from, to) in holes {
        if from > at {
            pieces.push((at, from - at));
        }
        at = at.max(to);
    }
    if width > at {
        pieces.push((at, width - at));
    }
    pieces
}

/// A track by its title, «Tune», or "track 9" while it is not known.
fn named(titles: &HashMap<i64, TrackMeta>, track: i64) -> String {
    titles.get(&track).map(|meta| format!("«{}»", meta.title)).unwrap_or_else(|| format!("track {track}"))
}

/// What the bar says of `listen` of set `doc`: the playhead's clock time
/// and what plays there, is waited for, or was skipped last; the end of
/// the set; or why listening failed.
pub fn where_words(listen: &Listen, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>) -> String {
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
        Now::Playing => match listen.skipped.last() {
            Some((skipped, why)) => format!("{clock} · skipped {}: {why}", named(titles, *skipped)),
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

/// The tracks marked on the night as can't play: those the summary says,
/// and those listening to set `set` skipped.
pub fn with_skipped(unplayable: &[i64], listen: Option<&Listen>, set: i64) -> Vec<i64> {
    let mut marked = unplayable.to_vec();
    for (track, _) in listen.filter(|listen| listen.set == set).map(|listen| listen.skipped.as_slice()).unwrap_or_default() {
        if !marked.contains(track) {
            marked.push(*track);
        }
    }
    marked
}

/// Where "skip ahead" goes from a wait for a render: in *whole night*, the
/// end of the run waited for; in *transitions*, the next stretch further
/// on in the set. None without the runs, or with nothing further on.
pub fn skip_ahead(listen: &Listen) -> Option<f64> {
    let runs = &listen.renders.as_ref()?.runs;
    match listen.cursor {
        super::listen::Cursor::Night(_) => place_at(runs, listen.second).map(|place| runs[place.run].to),
        super::listen::Cursor::Stretch(index) => {
            let stretches = stretches(runs);
            let here = stretches.get(index)?.second;
            stretches.iter().skip(index + 1).find(|stretch| stretch.second > here).map(|stretch| stretch.second)
        }
    }
}

/// Play set `doc` from its `second`: the listen to it going on goes there,
/// in its mode; else a new one, the whole night.
pub(super) fn play_here(listening: Listening, doc: &SetDoc, second: f64) {
    if listening.listen.peek().as_ref().is_some_and(|listen| listen.set == doc.id) {
        seek(listening, second);
    } else {
        play(listening, doc, Mode::Night, second);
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
    let mode = listen.as_ref().map(|listen| listen.mode).unwrap_or_default();
    let at = listen.as_ref().and_then(position);
    let building = (prepping.drafting)().is_some();
    let noting = draft();
    let ahead = listen.as_ref().filter(|listen| matches!(listen.now, Now::Rendering { .. })).and_then(skip_ahead);
    let words = match (off, &listen) {
        (Some(off), _) => off.to_string(),
        (None, Some(listen)) => where_words(listen, &doc, &titles),
        (None, None) => "plays the set's own mix, from the top".to_string(),
    };
    let note_title = match (at, building) {
        (_, true) => "a build is running: notes wait for it",
        (None, false) => "play the set, or a track from its card, first: a note goes at the playhead",
        (Some(_), false) => "note what's at the playhead (N)",
    };

    let add = {
        let doc_id = doc.id;
        move || {
            let Some(minute) = draft() else { return };
            let said = text.peek().trim().to_string();
            if prepping.doc.peek().as_ref().is_some_and(|doc| doc.id == doc_id) {
                prepping.edit(SetEdit::NoteAdd { minute, text: (!said.is_empty()).then_some(said) });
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
                        value: "{text}",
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
                        disabled: building,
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

/// While the night has a playhead: the clock's strip, but where the
/// transitions answer a click, seeks to where it is clicked. Over the
/// drawing `width` wide at `per_second`, with the transitions `bars`.
#[component]
pub(super) fn ListenScrub(width: f32, per_second: f32, bars: Vec<Bar>) -> Element {
    let listening = use_context::<Listening>();
    rsx! {
        for (x, w) in scrub_pieces(width, &hit_spans(&bars)) {
            div {
                key: "{x}",
                class: "listen-scrub",
                style: "left: {x}px; top: {PLOT_H}px; height: {AXIS_H}px; width: {w}px",
                title: "click to play from here",
                onclick: move |event: Event<MouseData>| seek(listening, scrub_second(event.element_coordinates().x + f64::from(x), per_second)),
            }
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
        assert_eq!(where_words(&base, &doc, &titles), "23:10 · rendering… 4 s of 15 ready");
        let skipped = Listen { now: Now::Playing, skipped: vec![(3, "is no longer available".into())], ..base.clone() };
        assert_eq!(where_words(&skipped, &doc, &titles), "23:10 · skipped «Tune»: is no longer available");
        assert_eq!(where_words(&Listen { now: Now::Ended, ..base }, &doc, &titles), "end of the set");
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
        assert_eq!(where_words(&at(Now::Playing), &doc, &titles), format!("{clock} · track 2"), "a title not known yet");
        assert_eq!(where_words(&at(Now::Paused), &doc, &titles), format!("{clock} · paused · track 2"));
        assert_eq!(where_words(&at(Now::Idle), &doc, &titles), format!("{clock} · stopped · track 2"));
        assert_eq!(where_words(&at(Now::Starting), &doc, &titles), format!("{clock} · starting · track 2"));
        assert_eq!(where_words(&at(Now::Asking), &doc, &titles), format!("{clock} · asking the server for the set…"));
        assert_eq!(where_words(&Listen { second: 10.0, ..at(Now::Playing) }, &doc, &titles), "23:00 · «Intro»");
        assert_eq!(where_words(&at(Now::Failed(OLD_SERVER.into())), &doc, &titles), OLD_SERVER);
    }

    #[test]
    fn the_scrub_leaves_the_transitions_to_their_clicks() {
        assert_eq!(scrub_pieces(100.0, &[(20.0, 10.0), (60.0, 10.0)]), vec![(0.0, 20.0), (30.0, 30.0), (70.0, 30.0)]);
        assert_eq!(scrub_pieces(100.0, &[(-5.0, 10.0), (95.0, 10.0)]), vec![(5.0, 90.0)], "holes kept inside the drawing");
        assert_eq!(scrub_pieces(100.0, &[(50.0, 20.0), (40.0, 20.0)]), vec![(0.0, 40.0), (70.0, 30.0)], "overlapping, in any order");
        assert_eq!(scrub_pieces(100.0, &[]), vec![(0.0, 100.0)]);
    }

    #[test]
    fn skipped_tracks_are_marked_on_their_own_set() {
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(0.0), second: 0.0, now: Now::Playing, skipped: vec![(7, "gone".into()), (2, "gone".into())], id: 1, renders: None };
        assert_eq!(with_skipped(&[2, 5], Some(&listen), 3), vec![2, 5, 7]);
        assert_eq!(with_skipped(&[2, 5], Some(&listen), 4), vec![2, 5], "another set's skips");
        assert_eq!(with_skipped(&[2], None, 3), vec![2]);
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
        let all = stretches(&renders.runs);
        let first = all.iter().position(|stretch| stretch.second > 0.0).unwrap();
        let next = all.iter().skip(first + 1).find(|stretch| stretch.second > all[first].second).map(|stretch| stretch.second);
        assert!(next.is_some());
        assert_eq!(skip_ahead(&Listen { mode: Mode::Transitions, cursor: Cursor::Stretch(first), ..listen.clone() }), next, "the next stretch further on");
        assert_eq!(skip_ahead(&Listen { mode: Mode::Transitions, cursor: Cursor::Stretch(all.len() - 1), ..listen }), None);
    }
}
