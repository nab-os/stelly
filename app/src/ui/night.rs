//! The night: the shape the player takes while a set is live, all of it on one
//! screen. What plays and how long is left of it, what comes in next, nearly
//! as large, the three after it, the night as it goes, and what steers it.
//!
//! - **The line** under the set's name says when the music ends, and how late
//!   that is, see `ends_words`.
//! - **The strip** draws the queue as it is now, requests and steering with
//!   it, on the clock it plays at, see `Strip`.
//! - **Request** opens over it, see `Requests`: each track says when it would
//!   play and how it mixes before it is put in.
//! - **End the night** asks once: now, or after the track playing. What
//!   played is kept by the server, see `Over`.
//!
//! What it says of a transition, a silence or a request is used by the rest of
//! the app too.

use super::dj::{clock_at, countdown, local_seconds, outgoing, MixNow, NowWave};
use super::library::Library;
use super::menu::{menu_button, ContextMenu, MenuTarget};
use super::mix_next::level_words;
use super::player::{end_night, request, set_steer, step, toggle, undo_edit, weigh, OutputPicker, Player};
use super::queue::use_clock;
use super::screens::toggle_like;
use super::{icons, place, Cover};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{request_spot, Command, Ends, Gap, May, Op, Playing, Session, Steer, Trouble};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::mixing::{level, level_of_score, level_why, Level};

/// How many transitions are listed after the next one.
const COMING: usize = 3;

/// One transition still to come: from a track into the next, at row `row`.
#[derive(Clone, Debug, PartialEq)]
pub struct ComingUp {
    pub from: RemoteTrack,
    pub to: RemoteTrack,
    /// The row of `to`.
    pub row: usize,
    /// Seconds from now until it mixes, when the lengths on the way are known.
    pub at: Option<f64>,
    /// How sure it is to sound right, `None` while that is not known: the
    /// mixer has not laid the queue out as it is, or the stream does not
    /// say its way.
    pub level: Option<Level>,
    /// Why it is only ok or risky, when something says; with no level, what
    /// is known instead.
    pub why: Option<String>,
}

/// A gap's level and why, see `ComingUp`. A gap the mixer
/// has not got to reads "mixing…", one played whole is risky, the queue
/// not being mixed there.
pub fn gap_level(gap: Option<Gap>) -> (Option<Level>, Option<String>) {
    match gap {
        Some(Gap::Mixed(Some(way))) => (Some(level(Some(way), None)), level_why(Some(way), None)),
        Some(Gap::Mixed(None)) => (None, Some("mixed".into())),
        Some(Gap::Cut(why)) => (Some(Level::Risky), level_why(None, Some(why))),
        Some(Gap::Whole) => (Some(Level::Risky), Some("not mixed".into())),
        Some(Gap::Waiting) | None => (None, Some("mixing\u{2026}".into())),
    }
}

/// The `n` transitions after Next's way in.
pub fn coming_up(session: &Session, position: f64, n: usize) -> Vec<ComingUp> {
    let first = session.index + 2;
    let rows = first..(first + n).min(session.queue.len()).max(first);
    // As the queue says them.
    let (starts, _) = session.night_starts(position);
    rows.map(|row| {
            let (level, why) = gap_level(session.gap(row - 1));
            ComingUp {
                from: session.queue[row - 1].clone(),
                to: session.queue[row].clone(),
                row,
                at: starts.get(row - session.index).copied(),
                level,
                why,
            }
        })
        .collect()
}

/// What is said when the output says something keeps it from playing,
/// and what is done about it: whether it is a silence, and the words.
/// `here` on the output itself.
pub fn trouble_words(trouble: &Trouble, here: bool) -> Option<(bool, String, &'static str)> {
    Some(match trouble {
        Trouble::Silent if here => (true, "No sound".into(), "Still trying: it starts again by itself."),
        Trouble::Silent => (true, "No sound".into(), "The device that plays is still trying: it starts again by itself."),
        Trouble::NothingPlays => (true, "Nothing in the queue can play".into(), "Queue something else, or press play to try again."),
        Trouble::Skipped { titles } => (false, skipped_words(titles)?, ""),
        Trouble::Rendering => (false, "Rendering this transition".into(), "It starts by itself."),
        Trouble::Unmixed { failed: false } => (false, "Not mixed yet".into(), "The track plays as it is until then."),
        Trouble::Unmixed { failed: true } => (false, "This mix could not be rendered".into(), "The track plays as it is."),
        // With the hour, see `away::back_line`.
        Trouble::Slept { .. } | Trouble::Other => return None,
    })
}

/// "“Gone Song” can't play, skipped", the first named when there are more.
fn skipped_words(titles: &[String]) -> Option<String> {
    let first = titles.first()?;
    Some(match titles.len() - 1 {
        0 => format!("\u{201c}{first}\u{201d} can't play, skipped"),
        more => format!("\u{201c}{first}\u{201d} and {more} more can't play, skipped"),
    })
}

/// What a control of the night sends for `op`: lighting a steer, or
/// putting a request in, on a queue that is not mixed turns mixing on
/// first. It assumes mixing: the mixer then lays runs over a mix
/// segment's rows, carrying its plan on, where a keeper's edit or the
/// request would otherwise break the segment into whole plays.
pub fn mixed_first(session: &Session, op: Op) -> Vec<Op> {
    let lights = matches!(op, Op::Steer { steer: Some(_) } | Op::Place { .. });
    if lights && !session.mixed {
        vec![Op::Mixed { on: true }, op]
    } else {
        vec![op]
    }
}

/// A steer button's words.
fn steer_name(steer: Steer) -> &'static str {
    match steer {
        Steer::Calmer => "Calmer",
        // Not "hold", which a player may do to the music.
        Steer::Hold => "As now",
        Steer::More => "More energy",
    }
}

/// The place to send for a request of `track`, weighed by `fits` on
/// `scored`, the session as the gaps were asked of, and whether it mixes
/// there. Stamped with that session's queue version, so that a queue
/// changed since, by Auto, Steer or another device, refuses it as stale.
pub fn request_command(scored: &Session, position: f64, track: RemoteTrack, fits: &[(usize, f64)]) -> (Command, bool) {
    let (at, mixes) = request_spot(scored, position, fits);
    (Command { queue_version: scored.queue_version, op: Op::Place { track, at, replace: false }, stamp: None }, mixes)
}

/// Where a request went, put in at row `at` of `session` as it was just
/// before: "plays at 23:42, after Silence", the clock left out when `now`
/// or a length on the way is not known, and ", cut in: nothing mixes
/// there" when it does not mix.
pub fn request_words(session: &Session, position: f64, now: Option<f64>, at: usize, mixes: bool) -> String {
    let before = at.checked_sub(1).and_then(|row| session.queue.get(row));
    let mut words = match (before, request_at(session, position, now, at)) {
        (Some(before), Some(when)) => format!("plays at {when}, after {}", before.title),
        (Some(before), None) => format!("plays after {}", before.title),
        (None, _) => "plays next".to_string(),
    };
    if !mixes {
        words.push_str(", cut in: nothing mixes there");
    }
    words
}

/// When a request put in at row `at` comes in, on the clock: in the place of
/// the row there, or as the queue ends.
fn request_at(session: &Session, position: f64, now: Option<f64>, at: usize) -> Option<String> {
    let starts = *session.night_starts(position).0.get(at.checked_sub(session.index)?)?;
    now.map(|now| clock_at(now, starts))
}

/// What the night says of its end, `position` seconds into the track playing
/// at `now` seconds since midnight: "on time, ends 02:00", "6 min late, ends
/// 02:06"; and whether it is late. When the music will really end, not when the
/// slot does. Hours away from its slot it is not that night, and only the end
/// is said. With the device that plays it `away`, it is a guess.
pub fn ends_words(session: &Session, position: f64, now: Option<f64>, away: bool) -> Option<(String, bool)> {
    let set = session.set.as_ref().filter(|set| !set.ended)?;
    let (starts, guessed) = session.night_starts(position);
    let row = set.closing.and_then(|after| session.queue.iter().position(|track| track.id == after));
    let ends = match row {
        Some(row) => starts.get(row.checked_sub(session.index)?)? + session.closing_length()?,
        None => *starts.last()?,
    };
    let now = now?;
    let at = clock_at(now, ends);
    if let Some(row) = row {
        return Some((format!("Ends after {}, at {at}", this_or_named(session, row)), false));
    }
    // Not all of it mixed yet, it is a minute or two either way.
    let at = if guessed || away { format!("about {at}") } else { at };
    let Some(slot) = &set.slot else { return Some((format!("ends {at}"), false)) };
    // The nearest the slot's end comes to it, over midnight or not.
    let off = (now + ends) / 60.0 - f64::from(slot.end);
    let off = (off + 720.0).rem_euclid(1440.0) - 720.0;
    let minutes = off.abs().round() as u32;
    let long = if minutes < 60 { format!("{minutes} min") } else { format!("{} h {:02}", minutes / 60, minutes % 60) };
    // Told to a couple of minutes, that is on time.
    Some(match minutes {
        0..=2 => (format!("on time, ends {at}"), false),
        3..=180 if off > 0.0 => (format!("{long} late, ends {at}"), true),
        3..=180 => (format!("{long} early, ends {at}"), false),
        _ => (format!("ends {at}"), false),
    })
}

/// The track at `row` in a sentence: "this track", or by its title when it is
/// another than the one playing.
fn this_or_named(session: &Session, row: usize) -> String {
    match session.queue.get(row).filter(|_| row != session.index) {
        Some(track) => format!("“{}”", track.title),
        None => "this track".into(),
    }
}

/// From when lighting a steer changes anything, seconds from now: the first
/// row to come that is not held, past what is locked as too near. None when
/// every track to come is.
pub fn steers_from(session: &Session, position: f64) -> Option<f64> {
    let starts = session.row_starts(position);
    let first = session.lock_row(position) + 1;
    // The last row is never steered.
    let row = (first..session.queue.len().saturating_sub(1)).find(|&row| !session.held_by_hand(row))?;
    starts.get(row - session.index).copied()
}

/// The sheet over the night, one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    Request,
    More,
    End,
}

/// The one open: here, so that a room's line can open its requests.
pub static SHEET: GlobalSignal<Option<Sheet>> = Signal::global(|| None);

/// Whether the waveform of what plays is shown, which is seldom wanted.
static WAVE: GlobalSignal<bool> = Signal::global(|| false);

/// The local clock, in seconds since midnight, for the whole of the night.
#[derive(Clone, Copy)]
struct Clock(Signal<Option<f64>>);

/// The night, in the player.
#[component]
pub fn Night() -> Element {
    let player = use_context::<Player>();
    let (mut open, mut queue_open) = (player.full_open, player.queue_open);
    // One clock for all of it, or its parts would say another minute.
    let now = use_context_provider(|| Clock(Signal::new(None))).0;
    let read = use_clock();
    use_effect(move || {
        let mut now = now;
        now.set(read());
    });
    // Shut with the player, or gone from by Back, it is not there next time.
    use_drop(|| *SHEET.write() = None);
    let session = player.session();
    let Some((track, set)) = session.current().cloned().zip(session.set.clone()) else { return rsx! {} };
    let away = player.away.read().is_some();
    let ends = ends_words(&session, player.position.read().0, now(), away);
    let late = ends.as_ref().is_some_and(|(_, late)| *late);

    rsx! {
        header { class: "playing-head night-head",
            button { class: "icon-btn", "aria-label": "Close", onclick: move |_| open.set(false), {icons::chevron()} }
            div { class: "playing-from",
                b { class: "ellipsis", "{set.name}" }
                span { class: if late { "on-air" } else { "muted" }, role: "status",
                    if set.closing.is_none() && !away { span { class: if ends.is_some() { "night-live" } else { "" }, "Live" } }
                    if let Some((words, _)) = ends { "{words}" }
                }
            }
            if let Some(now) = now() {
                span { class: "night-clock", "{clock_at(now, 0.0)}" }
            }
            div { class: "phone-only", OutputPicker {} }
            button {
                class: "icon-btn",
                "aria-label": "More",
                "aria-expanded": "{SHEET() == Some(Sheet::More)}",
                onclick: move |_| *SHEET.write() = Some(Sheet::More),
                "⋯"
            }
            button {
                class: if queue_open() { "icon-btn active" } else { "icon-btn" },
                "aria-label": "Queue",
                "aria-expanded": "{queue_open()}",
                onclick: move |_| queue_open.toggle(),
                {icons::queue()}
            }
        }
        div { class: "night",
            Faults {}
            Strip {}
            NowPlaying { track: track.clone() }
            if WAVE() {
                // In a list of one: its hooks are its track's.
                for track in std::iter::once(track) {
                    NowWave { key: "{track.id}", track_id: track.id }
                }
            }
            if set.closing.is_some() {
                Closing {}
            } else {
                Next {}
            }
            Controls {}
        }
        match SHEET() {
            Some(Sheet::Request) => rsx! { Requests {} },
            Some(Sheet::More) => rsx! { More {} },
            Some(Sheet::End) => rsx! { EndIt {} },
            None => rsx! {},
        }
    }
}

/// What keeps the night from playing, over everything else, see
/// `trouble_words`.
#[component]
fn Faults() -> Element {
    let player = use_context::<Player>();
    let now = use_context::<Clock>().0();
    let cut_off = use_context::<super::Space>().offline.read().is_some();
    if let Some(away) = player.away.read().clone().filter(|_| !cut_off) {
        return rsx! {
            div { class: "live-trouble night-away", role: "alert",
                div {
                    p { class: "live-trouble-words", "{super::away::words(&away)}" }
                    p { class: "live-trouble-more", "{super::away::there(&away)}" }
                }
                super::away::PlayHere {}
            }
        };
    }
    if let Some(words) = super::away::back_line(player, now, false) {
        return rsx! {
            div { class: "live-trouble night-away", role: "status", p { class: "live-trouble-words", "{words}" } }
        };
    }
    let said = said_trouble(player, cut_off);
    let Some((silent, words, more)) = said else { return rsx! {} };
    rsx! {
        div { class: if silent { "live-trouble silent" } else { "live-trouble" }, role: "alert",
            p { class: "live-trouble-words", "{words}" }
            if !more.is_empty() {
                p { class: "live-trouble-more", "{more}" }
            }
        }
    }
}

/// What is wrong with what plays, as this device can say it, `cut_off` from
/// the server or not.
pub fn said_trouble(player: Player, cut_off: bool) -> Option<(bool, String, &'static str)> {
    let here = player.output.read().zip(*player.me.read()).is_none_or(|(output, me)| output == me);
    match player.trouble.read().as_ref().and_then(|trouble| trouble_words(trouble, here)) {
        // What the output last said may have changed since.
        _ if cut_off && !here => Some((false, "The server doesn't answer".into(), "This device can't tell if it still plays.")),
        None if cut_off => Some((false, "The server doesn't answer".into(), "The music goes on for as long as this device holds it.")),
        said => said,
    }
}

/// How tall the strip is drawn.
const STRIP_H: f64 = 64.0;

/// A track on the strip.
#[derive(Clone, Debug, PartialEq)]
struct Star {
    x: f64,
    y: f64,
    r: f64,
    known: bool,
    /// It has played, or will not.
    dim: bool,
    /// The way into it is one to look at.
    risky: bool,
}

/// The queue laid along `width`, `position` seconds into the track playing:
/// each row's middle, those before the one playing as long as they were to
/// play, and where the playhead is; and the seconds from now at each end.
fn stars(session: &Session, position: f64, width: f64, energy: &HashMap<i64, f32>) -> (Vec<Star>, f64, (f64, f64)) {
    let (ahead, _) = session.night_starts(position);
    let mut starts: Vec<f64> = Vec::with_capacity(session.queue.len() + 1);
    let mut before = -position;
    for row in (0..session.index).rev() {
        before -= session.length(row).unwrap_or(stelly_core::mixing::UNKNOWN_LENGTH);
        starts.push(before);
    }
    starts.reverse();
    starts.extend(ahead);
    let (from, to) = (starts.first().copied().unwrap_or(0.0), starts.last().copied().unwrap_or(1.0));
    let x = |at: f64| (at - from) / (to - from).max(1.0) * width;
    let known: Vec<f32> = session.queue.iter().filter_map(|track| energy.get(&track.id)).copied().collect();
    let low = known.iter().copied().fold(f32::INFINITY, f32::min);
    let high = known.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let closing = session.set.as_ref().and_then(|set| set.closing);
    let ends = session.queue.iter().position(|track| Some(track.id) == closing);
    // No larger than keeps each apart from the next.
    let room = (width / session.queue.len().max(1) as f64 * 0.7).clamp(1.2, 4.0);
    let stars = session.queue.iter().enumerate().map(|(row, track)| {
        let energy = energy.get(&track.id).map(|energy| f64::from((energy - low) / (high - low).max(0.01)));
        let share = energy.unwrap_or(0.5);
        let way_in = row.checked_sub(1).filter(|_| row > session.index).and_then(|before| gap_level(session.gap(before)).0);
        Star {
            x: x((starts[row] + starts[row + 1]) / 2.0),
            y: STRIP_H - 24.0 - share * (STRIP_H - 34.0),
            r: room * (0.45 + 0.55 * share),
            known: energy.is_some(),
            dim: row < session.index || ends.is_some_and(|ends| row > ends),
            risky: way_in == Some(Level::Risky),
        }
    });
    (stars.collect(), x(0.0), (from, to))
}

/// The clock along the strip: where each mark lies and what it says, from
/// `from` to `to` seconds from `now`, no closer than they can be read.
fn ticks(now: f64, (from, to): (f64, f64), width: f64) -> Vec<(f64, String)> {
    let per_second = width / (to - from).max(1.0);
    let every = [900.0, 1800.0, 3600.0, 7200.0].into_iter().find(|every| every * per_second >= 56.0).unwrap_or(14400.0);
    let first = ((now + from) / every).ceil() as i64;
    (first..)
        .map(|k| k as f64 * every - now)
        .take_while(|at| *at <= to)
        .map(|at| ((at - from) * per_second, clock_at((now + at).rem_euclid(86_400.0), 0.0)))
        // Room for its words before the edge.
        .filter(|(x, _)| x + 36.0 <= width)
        .collect()
}

/// The night as it goes: every track of the queue a star along the clock, as
/// high as its energy, what has played dimmed, a ring where a risky one comes
/// in, and the playhead. Only drawn, never pressed.
#[component]
fn Strip() -> Element {
    let player = use_context::<Player>();
    let now = use_context::<Clock>().0;
    let mut width = use_signal(|| 340.0_f64);
    let ids = use_memo(move || player.queue.read().iter().map(|track| track.id).collect::<Vec<_>>());
    let energy = use_resource(move || {
        let ids = ids();
        async move { super::dj_shape::briefs_of(ids).await.into_iter().filter_map(|brief| Some((brief.track_id, brief.energy?))).collect::<HashMap<i64, f32>>() }
    });
    let session = player.session();
    let energy = energy.read().clone().unwrap_or_default();
    let w = width();
    let (stars, x, span) = stars(&session, player.position.read().0, w, &energy);
    let ticks = now().map(|now| ticks(now, span, w)).unwrap_or_default();
    rsx! {
        div {
            class: "night-strip",
            onresize: move |event| {
                if let Ok(size) = event.get_content_box_size() {
                    if size.width > 0.0 && (size.width - *width.peek()).abs() > 0.5 {
                        width.set(size.width);
                    }
                }
            },
            svg { width: "{w}", height: "{STRIP_H}", view_box: "0 0 {w} {STRIP_H}", role: "img", "aria-label": "The night, and where it is",
                for star in stars {
                    if star.risky {
                        circle { class: "prep-ring", cx: "{star.x}", cy: "{star.y}", r: "6" }
                    }
                    circle {
                        class: match (star.dim, star.known) { (true, _) => "prep-star played", (_, true) => "prep-star", _ => "prep-star unknown" },
                        cx: "{star.x}", cy: "{star.y}", r: "{star.r}",
                    }
                }
                for (x, words) in ticks {
                    line { class: "night-strip-tick", x1: "{x}", x2: "{x}", y1: "{STRIP_H - 17.0}", y2: "{STRIP_H - 13.0}" }
                    text { class: "night-strip-clock", x: "{x + 3.0}", y: "{STRIP_H - 3.0}", "{words}" }
                }
                line { class: "night-strip-now", x1: "{x.clamp(1.0, w - 1.0)}", x2: "{x.clamp(1.0, w - 1.0)}", y1: "2", y2: "{STRIP_H - 14.0}" }
            }
        }
    }
}

/// The track playing, and how long is left of it.
#[component]
fn NowPlaying(track: RemoteTrack) -> Element {
    rsx! {
        section { class: "night-now",
            for url in std::iter::once(track.image.clone()) {
                Cover { key: "{track.id}", url, class: "night-cover eager" }
            }
            div { class: "night-names",
                h2 { class: "night-title", "{track.title}" }
                p { class: "night-artist ellipsis", "{track.artist}" }
            }
            Countdown {}
        }
    }
}

/// How long until the next track comes in, or the music ends: its own
/// component, as it is drawn again with every move of the position.
#[component]
fn Countdown() -> Element {
    let player = use_context::<Player>();
    let now = use_context::<Clock>().0;
    let session = player.session();
    let position = player.position.read().0;
    let closing = session.set.as_ref().is_some_and(|set| set.closing.is_some() && set.closing == session.current().map(|track| track.id));
    let last = session.index + 1 >= session.queue.len();
    let length = if closing { session.closing_length() } else { session.length(session.index) };
    let said = if closing || last {
        length.filter(|length| position < *length).map(|length| format!("ends in {}", super::player::clock((length - position).ceil())))
    } else {
        countdown(&outgoing(&session), position, length, false)
    };
    let paused = !*player.playing.read();
    // Nobody knows, so nothing is counted: only about when it would be.
    if player.away.read().is_some() {
        let left = length.map(|length| length - position).filter(|left| *left > 0.0);
        let at = now().zip(left).map(|(now, left)| clock_at(now, left)).filter(|_| !paused);
        return rsx! {
            div { class: "night-countdown guessed",
                if let Some(at) = at {
                    span { class: "night-countdown-words", if closing || last { "ends about" } else { "mixes out about" } }
                    span { class: "night-countdown-time", "{at}" }
                }
            }
        };
    }
    rsx! {
        div { class: "night-countdown", role: "timer",
            if let Some(line) = said {
                {
                    let (words, time) = line.rsplit_once(' ').unwrap_or(("", line.as_str()));
                    rsx! {
                        span { class: "night-countdown-words", if paused { "paused, {words}" } else { "{words}" } }
                        span { class: "night-countdown-time", "{time}" }
                    }
                }
            }
        }
    }
}

/// A transition's level, by its mark and its word.
#[component]
fn Way(level: Option<Level>, #[props(default)] why: Option<String>) -> Element {
    let word = level.map_or("unknown", level_words);
    rsx! {
        span { class: "live-way {word}",
            span { class: "live-way-mark" }
            match (level, why) {
                (Some(_), Some(why)) => format!("{word}: {why}"),
                (Some(_), None) => word.to_string(),
                (None, why) => why.unwrap_or_default(),
            }
        }
    }
}

/// What comes in next, nearly as large as what plays, and the ones after it.
#[component]
fn Next() -> Element {
    let player = use_context::<Player>();
    let now = use_context::<Clock>().0;
    let session = player.session();
    let position = player.position.peek().0;
    let Some(next) = session.queue.get(session.index + 1).cloned() else {
        return rsx! {
            section { class: "night-next",
                p { class: "night-last", "This is the last track." if session.set.as_ref().is_some_and(Playing::is_kept) { " What played is kept as a set." } }
            }
        };
    };
    let (level, why) = gap_level(session.gap(session.index));
    let asked = session.set.as_ref().map(|set| set.asked.clone()).unwrap_or_default();
    let lines = coming_up(&session, position, COMING);
    let now = now();
    rsx! {
        section { class: "night-next",
            div { class: "night-next-one",
                Cover { url: next.image.clone(), class: "night-next-cover" }
                div { class: "night-names",
                    span { class: "muted", if asked.contains(&next.id) { "Next, a request" } else { "Next" } }
                    h3 { class: "night-next-title", "{next.title}" }
                    p { class: "night-next-artist", span { class: "ellipsis", "{next.artist}" } Way { level, why } }
                }
            }
            if !lines.is_empty() {
                ul { class: "night-coming",
                    for up in lines {
                        li { key: "{up.row}-{up.to.id}",
                            // An element of its own when it is known: a text
                            // once empty stays so on the screen.
                            if let Some(at) = now.zip(up.at).map(|(now, at)| clock_at(now, at)) {
                                span { class: "night-at", "{at}" }
                            }
                            span { class: "ellipsis night-coming-title", "{up.to.title}" }
                            if asked.contains(&up.to.id) { span { class: "night-asked", "request" } }
                            Way { level: up.level }
                        }
                    }
                }
            }
        }
    }
}

/// In the place of what comes next, that nothing does.
#[component]
fn Closing() -> Element {
    let player = use_context::<Player>();
    let session = player.session();
    let closing = session.set.as_ref().and_then(|set| set.closing);
    let after = session.queue.iter().position(|track| Some(track.id) == closing).map(|row| this_or_named(&session, row)).unwrap_or_default();
    let guest = *player.may.read() == May::Request;
    rsx! {
        section { class: "night-next night-closing",
            p { class: "night-last", "The night ends after {after}." }
            if !guest {
                button { class: "night-btn", onclick: move |_| end_night(player, Ends::AsPlanned), "Go on as planned" }
            }
        }
    }
}

/// Steering, *Mix now*, *Request* and pause, within a thumb's reach.
#[component]
fn Controls() -> Element {
    let player = use_context::<Player>();
    let now = use_context::<Clock>().0;
    let guest = *player.may.read() == May::Request;
    let session = player.session();
    let steer = session.steer;
    // Out of reach, it is not known to play: what is offered is to.
    let away = player.away.read().is_some();
    let playing = *player.playing.read() && !away;
    let waiting = if player.room.read().is_some() { player.crate_tracks.read().len() } else { 0 };
    let from = session.current().map_or(0, |track| track.id);
    let next = session.queue.get(session.index + 1).map_or(0, |next| next.id);
    let closing = session.set.as_ref().is_some_and(|set| set.closing.is_some());
    let light = move |which: Steer| {
        let session = player.peek_session();
        if session.steer == Some(which) {
            set_steer(player, None);
            return place::say(player, "Back to the set's own energy");
        }
        let Some(from) = steers_from(&session, player.position.peek().0) else {
            return place::say(player, "Every track to come is one of yours, or too near: there is nothing to steer");
        };
        set_steer(player, Some(which));
        let word = match which {
            Steer::Calmer => "Calmer",
            Steer::Hold => "The energy stays as it is now",
            Steer::More => "More energy",
        };
        place::say(player, match *now.peek() {
            Some(now) => format!("{word} from about {}: what is nearer stays", clock_at(now, from)),
            None => format!("{word}, after what is near"),
        });
    };
    rsx! {
        div { class: "night-controls",
            if !guest {
                div { class: "night-steer", role: "group", "aria-label": "The energy of what comes",
                    for which in [Steer::Calmer, Steer::Hold, Steer::More] {
                        button {
                            class: if steer == Some(which) { "on" } else { "" },
                            "aria-pressed": "{steer == Some(which)}",
                            disabled: closing,
                            onclick: move |_| light(which),
                            "{steer_name(which)}"
                        }
                    }
                }
                div { class: "night-acts",
                    button {
                        class: "night-btn night-pause",
                        "aria-label": if playing { "Pause" } else { "Play" },
                        onclick: move |_| toggle(player),
                        if playing { {icons::pause()} } else { {icons::play()} }
                    }
                    for next in std::iter::once(next) {
                        MixNow { key: "{next}", from, off: closing || away }
                    }
                    RequestButton { waiting, off: closing }
                }
            } else {
                div { class: "night-acts", RequestButton { waiting, off: closing } }
            }
        }
    }
}

#[component]
fn RequestButton(waiting: usize, off: bool) -> Element {
    rsx! {
        button {
            class: "night-btn primary",
            disabled: off,
            onclick: move |_| *SHEET.write() = Some(Sheet::Request),
            {icons::plus()}
            if waiting > 0 { "Request, {waiting} waiting" } else { "Request" }
        }
    }
}

/// A sheet over the night, shut by a press outside it, its cross or Escape.
#[component]
fn Over(name: String, class: &'static str, children: Element) -> Element {
    let shut = move |_| *SHEET.write() = None;
    rsx! {
        div { class: "sheet-over",
            onclick: shut,
            div {
                class: "sheet {class}",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": "{name}",
                onclick: move |event: Event<MouseData>| event.stop_propagation(),
                header { class: "sheet-head",
                    h2 { "{name}" }
                    button { class: "icon-btn", "aria-label": "Close", onclick: shut, {icons::close()} }
                }
                {children}
            }
        }
    }
}

/// What is seldom wanted.
#[component]
fn More() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let menu = use_context::<ContextMenu>().0;
    let undo = player.undo.read().clone();
    let guest = *player.may.read() == May::Request;
    let session = player.session();
    let Some((track, set)) = session.current().cloned().zip(session.set.clone()) else { return rsx! {} };
    let liked = library.is_liked("track", &track.id.to_string());
    let mut full_open = player.full_open;
    let skip = move |delta| {
        step(player, delta);
        *SHEET.write() = None;
    };
    rsx! {
        Over { name: set.name.clone(), class: "night-more",
            div { class: "night-more-track",
                button {
                    onclick: {
                        let id = track.id.to_string();
                        move |_| toggle_like("track", id.clone(), liked, library, player.status)
                    },
                    {icons::heart(liked)}
                    span { class: "ellipsis", if liked { "“{track.title}” is liked" } else { "Like “{track.title}”" } }
                }
                {menu_button(menu, MenuTarget::QueueEntry(session.index))}
            }
            button { onclick: move |_| *WAVE.write() = !WAVE(), {icons::waveform()} if WAVE() { "Hide the waveform" } else { "Show the waveform and where it mixes" } }
            if !guest {
                // Said for what they are: the track is left at once, unmixed.
                if let Some(next) = session.queue.get(session.index + 1) {
                    button { onclick: move |_| skip(1), {icons::next()} span { class: "ellipsis", "Skip to “{next.title}”" } span { class: "cuts", "cuts now" } }
                }
                if let Some(before) = session.index.checked_sub(1).and_then(|row| session.queue.get(row)) {
                    button { onclick: move |_| skip(-1), {icons::previous()} span { class: "ellipsis", "Back to “{before.title}”" } span { class: "cuts", "cuts now" } }
                }
                if let Some(undo) = undo {
                    button { onclick: move |_| { undo_edit(player); *SHEET.write() = None; }, {icons::back()} span { class: "ellipsis", "Undo: {undo}" } }
                }
                button { onclick: move |_| { full_open.set(false); super::sets::open_set(library, set.id); }, {icons::record()} "Open the set" }
                button { class: "danger", onclick: move |_| *SHEET.write() = Some(Sheet::End), {icons::stop()} "End the night" }
            }
        }
    }
}

/// How the night ends, asked once.
#[component]
fn EndIt() -> Element {
    let player = use_context::<Player>();
    let nights = *player.nights.read();
    let session = player.session();
    let name = session.set.as_ref().map(|set| set.name.clone()).unwrap_or_default();
    // Mixed into already, the next one is what is heard.
    let ends_after = session.would_end_after(player.position.read().0).map(|track| track.id);
    let after = session.queue.iter().position(|track| Some(track.id) == ends_after).map(|row| this_or_named(&session, row)).unwrap_or_default();
    let end = move |when| {
        end_night(player, when);
        *SHEET.write() = None;
    };
    rsx! {
        Over { name: "End “{name}”", class: "night-end",
            if session.set.as_ref().is_some_and(Playing::is_kept) {
                p { class: "muted", if nights { "What played is kept as a set." } else { "What played can be kept once it is over." } }
            }
            if nights && session.set.as_ref().is_some_and(|set| set.closing.is_none()) {
                button { class: "night-btn", onclick: move |_| end(Ends::AfterThis), "After {after}" }
            }
            button { class: "night-btn danger", onclick: move |_| end(Ends::Now), "Now, the music stops" }
            button { class: "night-btn quiet", onclick: move |_| *SHEET.write() = None, "Not yet" }
        }
    }
}

/// How long the server is given to say it has kept what played.
const KEEPS_WITHIN: std::time::Duration = std::time::Duration::from_secs(20);

/// Once the night is over: what became of what played.
#[component]
pub fn AfterIt() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let mut full_open = player.full_open;
    // Thrown away, or kept by hand, here.
    let mut done = use_signal(|| None::<String>);
    // The server keeps it by itself, but for an older one, and for one that
    // has not said so by now.
    let mut waited = use_signal(|| false);
    use_future(move || async move {
        tokio::time::sleep(KEEPS_WITHIN).await;
        waited.set(true);
    });
    let by_hand = !*player.nights.read() || waited();
    let Some(set) = player.set.read().clone().filter(|set| set.ended) else { return rsx! {} };
    let keep = move |_| {
        let Some((name, plan)) = player.peek_session().as_played() else { return };
        spawn(async move {
            done.set(Some(match super::sets::keep_as_played(name, plan).await {
                Ok(name) => format!("What played is kept as “{name}”."),
                Err(err) => format!("It could not be kept: {}", super::generate::failure(&err)),
            }));
        });
    };
    if !set.is_kept() {
        return rsx! {};
    }
    rsx! {
        section { class: "night-over",
            match (done(), set.kept) {
                (Some(done), _) => rsx! { p { "{done}" } },
                (None, Some(kept)) => rsx! {
                    p { "What played is kept as “{kept.name}”, {set.played.len()} tracks." }
                    div { class: "playing-does",
                        button { onclick: move |_| { full_open.set(false); super::sets::open_set(library, kept.id); }, "Open it" }
                        button {
                            onclick: move |_| {
                                let (id, thrown) = (kept.id, std::rc::Rc::new(std::cell::Cell::new(true)));
                                done.set(Some("What played is thrown away.".into()));
                                let back = thrown.clone();
                                place::say_undo("What played is thrown away".into(), std::rc::Rc::new(move || {
                                    back.set(false);
                                    let mut done = done;
                                    let _ = done.try_write().map(|mut done| *done = None);
                                }));
                                // Once it can't be undone any more.
                                spawn_forever(async move {
                                    tokio::time::sleep(place::UNDO_FOR).await;
                                    if thrown.get() {
                                        if let Err(err) = backend().delete_set(id).await {
                                            place::say_failed(super::generate::failure(&err));
                                        }
                                    }
                                });
                            },
                            "Throw it away"
                        }
                    }
                },
                (None, None) if by_hand => rsx! { div { class: "playing-does", button { onclick: keep, "Keep what played" } } },
                (None, None) => rsx! { p { class: "muted", "Keeping what played…" } },
            }
        }
    }
}

/// How many tracks a request's search lists, of how many found.
const SHOWN: usize = 8;
const FOUND: usize = 60;

/// Where a track asked for would go, as its line says it.
#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    /// It mixes in there, this well, at this time.
    Mixes(Level, Option<String>),
    /// Nothing mixes into it: it would cut in then.
    Cuts(Option<String>),
    /// It is in the night already: coming up then, or played.
    Coming(Option<String>),
    Now,
    Played,
    /// It could not be weighed.
    Unknown,
    /// It waits for whoever runs the set, who places it.
    Theirs,
    /// The same, as nothing mixes into it.
    TheirsToCut,
}

/// Where `track` would go in `session`, as `fits` weigh its places, see
/// `request_spot`.
pub fn spot(session: &Session, position: f64, now: Option<f64>, fits: &[(usize, f64)]) -> Spot {
    let (at, mixes) = request_spot(session, position, fits);
    let when = request_at(session, position, now, at);
    let score = fits.iter().find(|(row, _)| *row == at).map_or(0.0, |(_, score)| *score);
    if mixes { Spot::Mixes(level_of_score(score), when) } else { Spot::Cuts(when) }
}

/// Where a track already in the night is, if it is.
pub fn already(session: &Session, position: f64, now: Option<f64>, track: i64) -> Option<Spot> {
    let row = session.queue.iter().position(|queued| queued.id == track)?;
    let ahead = row.checked_sub(session.index).filter(|ahead| *ahead > 0);
    Some(match ahead {
        Some(ahead) => Spot::Coming(now.zip(session.night_starts(position).0.get(ahead).copied()).map(|(now, at)| clock_at(now, at))),
        None if row == session.index => Spot::Now,
        None => Spot::Played,
    })
}

/// A request's line, and whether to warn of it.
pub fn spot_words(spot: &Spot) -> (String, bool) {
    let at = |when: &Option<String>| when.as_ref().map(|at| format!(" at {at}")).unwrap_or_default();
    match spot {
        Spot::Mixes(level, when) => (format!("{}, would play{}", level_words(*level), at(when)), false),
        Spot::Cuts(when) => (format!("would cut in{}: mixes with nothing", at(when)), true),
        Spot::Coming(when) => (format!("coming up already{}", at(when)), false),
        Spot::Now => ("playing now".into(), false),
        Spot::Played => ("played already tonight".into(), false),
        Spot::Theirs => ("whoever runs the set places it".into(), false),
        Spot::TheirsToCut => ("whoever runs the set decides: it mixes with nothing".into(), false),
        Spot::Unknown => ("its place is found once it is put in".into(), false),
    }
}

/// What a button that puts a track in at `spot` is called.
pub fn offer_words(spot: &Spot) -> String {
    let at = |when: &Option<String>| when.as_ref().map(|at| format!(" at {at}")).unwrap_or_default();
    match spot {
        Spot::Mixes(level, when) => format!("Put it in{}, {}", at(when), level_words(*level)),
        Spot::Cuts(when) => format!("Cut it in{}", at(when)),
        _ => "Put it in".into(),
    }
}

/// How many releases of one recording are weighed against each other.
const RELEASES: usize = 4;

/// `found` in the order they are listed for what was typed: a title that is
/// just that, then the liked ones, then as they came. The releases of one
/// recording are one line, the liked ones first: by its code, or by name where
/// one has none.
pub fn ordered(mut found: Vec<crate::api::TrackMeta>, typed: &str, liked: impl Fn(i64) -> bool) -> Vec<Vec<crate::api::TrackMeta>> {
    let typed = typed.trim().to_lowercase();
    found.sort_by_key(|meta| (meta.title.to_lowercase() != typed, !liked(meta.track_id)));
    let same = |a: &crate::api::TrackMeta, b: &crate::api::TrackMeta| {
        let named = a.title.to_lowercase() == b.title.to_lowercase() && a.artist.to_lowercase() == b.artist.to_lowercase();
        match (&a.isrc, &b.isrc) {
            (Some(a), Some(b)) => a == b,
            _ => named,
        }
    };
    let mut lines: Vec<Vec<crate::api::TrackMeta>> = Vec::new();
    for meta in found {
        match lines.iter_mut().find(|line| same(&line[0], &meta)) {
            Some(line) if line.len() < RELEASES => line.push(meta),
            Some(_) => {}
            None => lines.push(vec![meta]),
        }
    }
    lines.truncate(SHOWN);
    lines
}

/// A release of a recording, and how its places in the night are weighed.
#[derive(Clone, Debug, Default)]
pub struct Release {
    id: i64,
    liked: bool,
    fits: Vec<(usize, f64)>,
}

/// Which of the releases of one recording a line is about, the liked first in
/// `weighed`: one in the night already, else the one that mixes best, a liked
/// one before the others that mix.
pub fn of_releases(session: &Session, position: f64, weighed: &[Release]) -> usize {
    if let Some(there) = weighed.iter().position(|release| session.holds(release.id)) {
        return there;
    }
    let rank = |Release { liked, fits, .. }: &Release| {
        let (at, mixes) = request_spot(session, position, fits);
        let score = fits.iter().find(|(row, _)| *row == at).map_or(0.0, |(_, score)| *score);
        (mixes, mixes && *liked, if mixes { score } else { 0.0 })
    };
    let mut best = 0;
    for (at, one) in weighed.iter().enumerate().skip(1) {
        if rank(one) > rank(&weighed[best]) {
            best = at;
        }
    }
    best
}

/// *Request*, over the night: a track by its title or artist, each saying
/// where it would go; in a room, those asked for and waiting first.
#[component]
fn Requests() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let mut query = use_signal(String::new);
    let asking = use_signal(|| None::<i64>);
    library.ensure_liked_loaded();
    let found = use_resource(move || {
        let text = query.read().trim().to_string();
        async move {
            if text.chars().count() < 2 {
                return Ok((text, Vec::new()));
            }
            tokio::time::sleep(super::DEBOUNCE).await;
            let found = backend().space_search_all(&text, FOUND).await.map_err(|err| super::generate::failure(&err))?;
            super::remember(&found.tracks);
            Ok::<_, String>((text, found.tracks))
        }
    });
    let waiting: Vec<RemoteTrack> = if player.room.read().is_some() { player.crate_tracks.read().clone() } else { Vec::new() };
    let runs = *player.may.read() == May::All;
    let room = player.room.read().clone();
    let typed = query.read().trim().chars().count();
    rsx! {
        Over { name: "Request", class: "night-request",
            div { class: "sheet-search",
                {icons::search()}
                input {
                    r#type: "search",
                    placeholder: "A title or an artist",
                    "aria-label": "A title or an artist",
                    autofocus: true,
                    onmounted: move |field| async move {
                        let _ = field.set_focus(true).await;
                    },
                    // Not bound to it: written back while typing, it loses keys.
                    oninput: move |event| query.set(event.value()),
                }
            }
            div { class: "sheet-list",
                if typed < 2 && !waiting.is_empty() {
                    h3 { "Asked for" }
                    ul {
                        for track in waiting {
                            li { key: "{track.id}",
                                Asked { releases: vec![track.clone()], asking, by: room.as_ref().and_then(|room| room.adder(track.id).map(str::to_string)), waits: runs }
                            }
                        }
                    }
                }
                match &*found.read() {
                    Some(Err(err)) => rsx! { p { class: "muted", "{err}" } },
                    Some(Ok((text, list))) if text.chars().count() >= 2 && list.is_empty() => rsx! { p { class: "muted", "Nothing on the map is called “{text}”." } },
                    Some(Ok((text, list))) if !list.is_empty() => rsx! {
                        ul {
                            for line in ordered(list.clone(), text, |id| library.is_liked("track", &id.to_string())) {
                                li { key: "{line[0].track_id}", Asked { releases: line.iter().map(|meta| meta.as_remote()).collect::<Vec<_>>(), asking } }
                            }
                        }
                    },
                    _ => rsx! { if typed < 2 { p { class: "muted", "It goes in where it mixes best, ten minutes from now or later." } } },
                }
            }
        }
    }
}

/// A track to put in the night, by the one of its `releases` that goes best,
/// see `of_releases`: where it would go, and *Put in*. One that `waits` was
/// asked for in a room, and can be refused.
#[component]
fn Asked(releases: Vec<RemoteTrack>, asking: Signal<Option<i64>>, #[props(default)] by: Option<String>, #[props(default)] waits: bool) -> Element {
    let player = use_context::<Player>();
    let mut asking = asking;
    let now = use_context::<Clock>().0;
    let library = use_context::<Library>();
    let version = use_memo(move || player.laid.read().0);
    let ids: Vec<i64> = releases.iter().map(|track| track.id).collect();
    // The place of the one to put in, and how it is weighed there.
    let weighed = use_resource(use_reactive!(|ids| {
        version();
        async move {
            let session = player.peek_session();
            // Copied out: held through the question, the position could not
            // move meanwhile.
            let position = player.position.peek().0;
            if let Some(there) = ids.iter().position(|id| session.holds(*id)) {
                return (there, Ok(Vec::new()));
            }
            let first = weigh(&session, position, ids[0]).await;
            // Another release is only wanted where this one does not mix.
            if ids.len() == 1 || first.as_ref().is_ok_and(|fits| request_spot(&session, position, fits).1) {
                return (0, first);
            }
            let others = futures_util::future::join_all(ids[1..].iter().map(|&id| weigh(&session, position, id))).await;
            let fits: Vec<_> = std::iter::once(first).chain(others).collect();
            let known: Vec<_> = ids.iter().zip(&fits).map(|(&id, fits)| Release { id, liked: library.is_liked("track", &id.to_string()), fits: fits.clone().unwrap_or_default() }).collect();
            let best = of_releases(&session, position, &known);
            (best, fits[best].clone())
        }
    }));
    let (best, fits) = weighed.read().clone().map_or((0, None), |(best, fits)| (best, Some(fits)));
    let track = releases[best.min(releases.len() - 1)].clone();
    let id = track.id;
    let session = player.session();
    let position = player.position.peek().0;
    let where_to = already(&session, position, now(), id).or_else(|| match &fits {
        Some(Ok(fits)) => Some(spot(&session, position, now(), fits)),
        Some(Err(_)) => Some(Spot::Unknown),
        None => None,
    });
    let (guest, nights) = (*player.may.read() == May::Request, *player.nights.read());
    // On a server older than the app it waits aside where nothing is mixed,
    // and goes in elsewhere, cut in or not.
    let waits_aside = guest && !session.mixed && !nights;
    let where_to = where_to.map(|spot| match spot {
        Spot::Mixes(..) | Spot::Cuts(_) | Spot::Unknown if waits_aside => Spot::Theirs,
        Spot::Cuts(_) if guest && nights => Spot::TheirsToCut,
        spot => spot,
    });
    let aside = matches!(where_to, Some(Spot::Theirs | Spot::TheirsToCut));
    let there = matches!(where_to, Some(Spot::Coming(_) | Spot::Now | Spot::Played));
    let (words, warns) = where_to.as_ref().map(spot_words).unwrap_or(("finding its place…".into(), false));
    rsx! {
        div { class: "asked",
            Cover { url: track.image.clone(), class: "thumb" }
            div { class: "asked-text",
                span { class: "title ellipsis", "{track.title}" }
                span { class: "muted ellipsis", "{track.artist}" if let Some(by) = by { ", asked by {by}" } }
                span { class: if warns { "asked-where warns" } else { "asked-where" }, "{words}" }
            }
            if waits {
                button { class: "night-btn quiet", onclick: move |_| super::player::uncrate(player, id), "No" }
            }
            if !there {
                button {
                    class: "night-btn",
                    disabled: asking().is_some(),
                    onclick: move |_| {
                        let track = track.clone();
                        asking.set(Some(id));
                        // Shut meanwhile, it is put in all the same.
                        spawn_forever(async move {
                            let title = track.title.clone();
                            let went = request(player, track, local_seconds().await).await;
                            let failed = went.is_err();
                            place::say(player, match went {
                                Ok(went) => format!("“{title}” {went}"),
                                Err(why) => format!("“{title}” could not be put in: {why}"),
                            });
                            let _ = asking.try_write().map(|mut asking| *asking = None);
                            if !failed {
                                *SHEET.write() = None;
                            }
                        });
                    },
                    match (asking() == Some(id), aside) {
                        (true, true) => "Asking…",
                        (false, true) => "Ask for it",
                        (true, false) => "Putting it in…",
                        (false, false) => "Put in",
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::request_rows;

    #[test]
    fn a_silence_and_a_skipped_track_are_said() {
        let words = |trouble: Trouble| trouble_words(&trouble, true).map(|(silent, words, _)| (silent, words));
        assert_eq!(words(Trouble::Silent), Some((true, "No sound".into())));
        let skipped = |titles: &[&str]| Trouble::Skipped { titles: titles.iter().map(|title| title.to_string()).collect() };
        assert_eq!(words(skipped(&["Gone Song"])), Some((false, "\u{201c}Gone Song\u{201d} can't play, skipped".into())));
        assert_eq!(words(skipped(&["A", "B", "C"])), Some((false, "\u{201c}A\u{201d} and 2 more can't play, skipped".into())));
        assert_eq!(words(Trouble::Other), None, "a word from a newer output");
    }

    use crate::api::{MixCue, MixWay};
    use crate::session::{Group, GroupKind, MixSegment};
    use stelly_core::mixing::CutWhy;

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), duration: Some(300), ..RemoteTrack::default() }
    }

    /// A stream over `ids`, each part 100 seconds from the swap into it,
    /// mixing into the next by a way of the score given, one fewer than ids.
    fn stream(ids: &[i64], ways: &[MixWay]) -> MixSegment {
        let cues = ids
            .iter()
            .enumerate()
            .map(|(at, &track_id)| {
                let enters = at as f64 * 100.0;
                let last = at + 1 == ids.len();
                MixCue {
                    track_id,
                    enters,
                    leaves: enters + 130.0,
                    transition: (!last).then_some((enters + 100.0, enters + 130.0)),
                    swap: (!last).then_some(enters + 115.0),
                    own: Some((enters - 20.0, 1.0)),
                }
            })
            .collect();
        MixSegment { key: "run".into(), seconds: ids.len() as f64 * 100.0 + 30.0, cues, ways: ways.to_vec(), ..MixSegment::default() }
    }

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ratio: 1.0, key_steps: Some(1), out_at: (120.0, 150.0), ..MixWay::default() }
    }

    fn queue(ids: impl IntoIterator<Item = i64>) -> Vec<RemoteTrack> {
        ids.into_iter().map(track).collect()
    }

    #[test]
    fn coming_up_lists_the_three_after_next_with_their_levels() {
        let clash = MixWay { key_steps: Some(4), ..way(4, 0.4) };
        let ways = [way(2, 0.7), way(3, 0.6), clash, way(5, 0.2), way(6, 0.9)];
        let session = Session {
            queue: queue(1..=6),
            mixing: vec![stream(&[1, 2, 3, 4, 5, 6], &ways)],
            mixed: true,
            ..Session::default()
        };
        let got = coming_up(&session, 10.0, 3);
        type Line<'a> = (i64, i64, usize, Option<Level>, Option<&'a str>);
        let rows: Vec<Line> = got.iter().map(|up| (up.from.id, up.to.id, up.row, up.level, up.why.as_deref())).collect();
        assert_eq!(
            rows,
            vec![
                (2, 3, 2, Some(Level::Smooth), None),
                (3, 4, 3, Some(Level::Ok), Some("key clash")),
                (4, 5, 4, Some(Level::Risky), Some("weak blend"))
            ],
            "Next's own way in, 1 into 2, is not among them"
        );
        // Each at the time it takes over: 3 does 205 seconds from now.
        assert_eq!(got[0].at, Some(205.0));
        let queued = super::super::queue::night_rows(&session, 10.0, Some(0.0));
        assert_eq!(got.iter().map(|up| up.at.map(|at| clock_at(0.0, at))).collect::<Vec<_>>(), queued[2..5].iter().map(|row| row.at.clone()).collect::<Vec<_>>(), "as the queue says");
        // Fewer near the queue's end.
        assert_eq!(coming_up(&Session { index: 3, ..session.clone() }, 10.0, 3).len(), 1);
        assert!(coming_up(&Session { index: 5, ..session }, 10.0, 3).is_empty());
    }

    #[test]
    fn coming_up_has_a_time_even_when_lengths_are_not_known() {
        // Tracks from the space carry no length: each counts four minutes.
        let mut session = Session { queue: queue(1..=6), mixed: true, position: 3.0, ..Session::default() };
        for track in &mut session.queue {
            track.duration = None;
        }
        let at: Vec<Option<f64>> = coming_up(&session, 3.0, 3).iter().map(|up| up.at).collect();
        assert_eq!(at, vec![Some(477.0), Some(717.0), Some(957.0)]);
    }

    #[test]
    fn a_cut_reads_as_risky_with_its_reason() {
        let session = Session {
            queue: queue(1..=6),
            mixed: true,
            cuts: vec![3],
            cut_why: vec![(3, CutWhy::Tempo)],
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!(got.len(), 3);
        assert_eq!((got[0].level, got[0].why.as_deref()), (None, Some("mixing\u{2026}")), "nothing said of 2 into 3 yet");
        assert_eq!((got[1].from.id, got[1].level, got[1].why.as_deref()), (3, Some(Level::Risky), Some("tempo too far")));
    }

    #[test]
    fn a_gap_from_an_old_layout_waits_and_one_played_whole_is_risky() {
        // Laid out for the queue before an edit: its cut no longer says.
        let session = Session {
            queue: queue(1..=6),
            mixed: true,
            cuts: vec![3],
            cut_why: vec![(3, CutWhy::Tempo)],
            queue_version: 4,
            laid_for: 3,
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!((got[1].level, got[1].why.as_deref()), (None, Some("mixing\u{2026}")));
        // Not mixed, playing a mix segment: past it each plays whole.
        let mix = stream(&[1, 2], &[way(2, 0.7)]);
        let session = Session {
            queue: queue(1..=5),
            groups: vec![Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![1, 2], continued: false }],
            ..Session::default()
        };
        let got = coming_up(&session, 0.0, 3);
        assert_eq!((got[0].level, got[0].why.as_deref()), (Some(Level::Risky), Some("not mixed")));
    }

    #[test]
    fn lighting_a_steer_or_requesting_mixes_the_queue_first() {
        let unmixed = Session { queue: queue(1..=3), ..Session::default() };
        let place = Op::Place { track: track(9), at: 2, replace: false };
        let mixed_on = Op::Mixed { on: true };
        for op in [Op::Steer { steer: Some(Steer::Calmer) }, place.clone()] {
            assert_eq!(mixed_first(&unmixed, op.clone()), vec![mixed_on.clone(), op]);
        }
        // Putting one out, or a queue mixed already, sends it alone.
        let out = Op::Steer { steer: None };
        assert_eq!(mixed_first(&unmixed, out.clone()), vec![out]);
        let mixed = Session { mixed: true, ..unmixed };
        assert_eq!(mixed_first(&mixed, place.clone()), vec![place]);
    }

    #[test]
    fn a_request_is_sent_against_the_queue_it_was_weighed_on() {
        let mut session = six();
        session.queue_version = 7;
        let (command, mixes) = request_command(&session, 0.0, track(9), &[(4, 0.6)]);
        assert_eq!(command.queue_version, 7, "the version scored, not the one current when it is sent");
        assert_eq!(command.op, Op::Place { track: track(9), at: 4, replace: false });
        assert!(mixes);
        let (command, mixes) = request_command(&session, 0.0, track(9), &[]);
        assert_eq!((command.queue_version, mixes), (7, false));
        assert_eq!(command.op, Op::Place { track: track(9), at: 3, replace: false });
    }

    /// Six tracks of 300 seconds from the start of the first: rows up to 2
    /// start within ten minutes and are locked.
    fn six() -> Session {
        Session { queue: queue(1..=6), mixed: true, ..Session::default() }
    }

    #[test]
    fn a_request_goes_where_it_mixes_best_after_the_lock_row() {
        let session = six();
        assert_eq!(session.lock_row(0.0), 2);
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.4), (4, 0.6), (5, 0.2)]), (4, true));
        // A row up to the lock row is not taken, however well it fits.
        assert_eq!(request_spot(&session, 0.0, &[(2, 0.9), (3, 0.36)]), (3, true));
        // The first of equals.
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.5), (4, 0.5)]), (3, true));
        // The gaps asked of are after the lock row and mix within twenty
        // minutes: after row 2 at 900 seconds and row 3 at 1200.
        assert_eq!(request_rows(&session, 0.0), vec![3, 4]);
    }

    #[test]
    fn a_row_of_unknown_length_counts_four_minutes_for_a_request() {
        let mut session = six();
        session.queue[3].duration = None;
        // Row 3 counts 240 seconds: the gap after it mixes at 1140, within
        // twenty minutes, the one after at 1440.
        assert_eq!(request_rows(&session, 0.0), vec![3, 4]);
    }

    #[test]
    fn a_request_says_when_it_plays_and_after_what() {
        let session = six();
        // Row 3 comes in as row 2, t3, ends 900 seconds from now.
        assert_eq!(request_words(&session, 0.0, Some(22.0 * 3600.0), 3, true), "plays at 22:15, after t3");
        assert_eq!(request_words(&session, 0.0, None, 3, false), "plays after t3, cut in: nothing mixes there");
        // At the queue's end, once it has played out.
        assert_eq!(request_words(&session, 0.0, Some(0.0), 6, true), "plays at 00:30, after t6");
    }

    #[test]
    fn a_request_that_fits_nowhere_goes_after_the_lock_row_as_a_cut() {
        let session = six();
        assert_eq!(request_spot(&session, 0.0, &[(3, 0.2), (4, 0.34)]), (3, false));
        assert_eq!(request_spot(&session, 0.0, &[]), (3, false));
    }

    fn night(end: u16) -> Session {
        let slot = stelly_core::sets::Slot { start: 22 * 60, end, ..Default::default() };
        Session { set: Some(crate::session::Playing { slot: Some(slot), ..Default::default() }), ..six() }
    }

    #[test]
    fn the_night_says_when_it_ends_and_how_late_that_is() {
        // Six tracks of five minutes from their start: half an hour.
        let at = |hours: f64, end: u16| ends_words(&night(end), 0.0, Some(hours * 3600.0), false).unwrap();
        assert_eq!(at(1.5, 120), ("on time, ends 02:00".into(), false));
        assert_eq!(at(1.6, 120), ("6 min late, ends 02:06".into(), true));
        assert_eq!(at(1.25, 120), ("15 min early, ends 01:45".into(), false));
        // Over midnight, both ways round.
        assert_eq!(at(23.6, 0), ("6 min late, ends 00:06".into(), true));
        assert_eq!(at(23.4, 10), ("16 min early, ends 23:54".into(), false));
        assert_eq!(at(2.75, 120).0, "1 h 15 late, ends 03:15");
        // Tried in the afternoon, it is no night to be late for.
        assert_eq!(at(14.0, 120), ("ends 14:30".into(), false));
        let mut closing = night(120);
        closing.set.as_mut().unwrap().closing = Some(1);
        assert_eq!(ends_words(&closing, 60.0, Some(3600.0), false).unwrap().0, "Ends after this track, at 01:04");
        closing.set.as_mut().unwrap().closing = Some(2);
        assert_eq!(ends_words(&closing, 60.0, Some(3600.0), false).unwrap().0, "Ends after “t2”, at 01:09", "the one coming in");
        assert_eq!(ends_words(&night(120), 0.0, None, false), None, "the clock is not known yet");
        assert_eq!(ends_words(&six(), 0.0, Some(0.0), false), None, "no set");
    }

    #[test]
    fn steering_says_from_when_or_that_there_is_nothing_to() {
        let mut session = six();
        // Up to row 2 is too near; row 3 starts in a quarter of an hour.
        assert_eq!(steers_from(&session, 0.0), Some(900.0));
        session.locked = vec![4];
        assert_eq!(steers_from(&session, 0.0), Some(1200.0));
        session.locked = vec![4, 5];
        assert_eq!(steers_from(&session, 0.0), None, "the last is never steered");
    }

    #[test]
    fn a_request_says_where_it_would_go_before_it_is_put_in() {
        let session = six();
        let words = |fits: &[(usize, f64)]| spot_words(&spot(&session, 0.0, Some(22.0 * 3600.0), fits));
        assert_eq!(words(&[(3, 0.5), (4, 0.8)]), ("smooth, would play at 22:20".into(), false));
        assert_eq!(words(&[(3, 0.1)]), ("would cut in at 22:15: mixes with nothing".into(), true));
        let offer = |fits: &[(usize, f64)], now| offer_words(&spot(&session, 0.0, now, fits));
        assert_eq!(offer(&[(4, 0.8)], Some(22.0 * 3600.0)), "Put it in at 22:20, smooth");
        assert_eq!(offer(&[(3, 0.1)], Some(22.0 * 3600.0)), "Cut it in at 22:15");
        assert_eq!(offer(&[(3, 0.1)], None), "Cut it in");
        let there = |track| already(&session, 0.0, Some(0.0), track).map(|spot| spot_words(&spot).0);
        assert_eq!((there(3).unwrap().as_str(), there(1).unwrap().as_str(), there(9)), ("coming up already at 00:10", "playing now", None));
    }

    #[test]
    fn the_very_title_then_the_liked_come_first() {
        let meta = |id: i64, title: &str| crate::api::TrackMeta { track_id: id, title: title.into(), ..Default::default() };
        let found = vec![meta(1, "Scars of Love"), meta(2, "Old Scars"), meta(3, "Scars")];
        let ids = |found| ordered(found, " scars", |id| id == 2 || id == 5).iter().map(|line| line.iter().map(|meta| meta.track_id).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(ids(found.clone()), vec![vec![3], vec![2], vec![1]]);
        // Three releases of one recording are one line, the liked one first.
        let again = [found, vec![meta(4, "scars"), meta(5, "Scars")]].concat();
        assert_eq!(ids(again.clone()), vec![vec![5, 3, 4], vec![2], vec![1]]);
        // By their codes, another recording of the same name is another line.
        let coded = again.into_iter().zip(["a", "b", "c", "c", "d"]).map(|(meta, code)| crate::api::TrackMeta { isrc: Some(code.into()), ..meta }).collect();
        assert_eq!(ids(coded), vec![vec![5], vec![3, 4], vec![2], vec![1]]);
    }

    #[test]
    fn of_a_recordings_releases_the_one_that_goes_best_is_put_in() {
        let session = six();
        let release = |liked: bool, id: i64, fits: &[(usize, f64)]| Release { id, liked, fits: fits.to_vec() };
        let of = |weighed: &[Release]| of_releases(&session, 0.0, weighed);
        assert_eq!(of(&[release(true, 11, &[(3, 0.6)]), release(false, 12, &[(3, 0.9)])]), 0, "the liked one mixes too");
        assert_eq!(of(&[release(true, 11, &[(3, 0.1)]), release(false, 12, &[(3, 0.5)]), release(false, 13, &[(4, 0.7)])]), 2, "it does not");
        assert_eq!(of(&[release(true, 11, &[]), release(false, 12, &[])]), 0);
        assert_eq!(of(&[release(true, 11, &[(3, 0.9)]), release(false, 5, &[])]), 1, "one is in the night");
    }

    #[test]
    fn the_strip_is_the_queue_on_the_clock_it_plays_at() {
        let session = Session { index: 2, ..six() };
        let energy = HashMap::from([(1, 0.2), (3, 0.8)]);
        let (stars, now, span) = stars(&session, 60.0, 180.0, &energy);
        assert_eq!((stars.len(), span), (6, (-660.0, 1140.0)));
        assert_eq!((now, stars[2].x), (66.0, 75.0));
        assert!(stars[0].dim && !stars[2].dim && stars[0].y > stars[2].y && !stars[1].known);
        // Half an hour on 180 px: a mark each quarter of an hour.
        let marks = ticks(22.0 * 3600.0, span, 180.0);
        assert_eq!(marks, vec![(66.0, "22:00".to_string())], "one at 22:15 has no room for its words");
    }
}
